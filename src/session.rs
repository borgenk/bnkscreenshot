//! The session: what the user has selected, annotated and drawn, as a pure
//! state machine. The app feeds it pointer and key commands; layout and scene
//! read it. It knows nothing of Wayland, fonts or pixels.
//!
//! ```text
//!            drag >= 4 px, window click, Enter
//!  Selecting ------------------------------------> Annotating
//!      ^  |                                         |   ^   |  ^
//!      |  | Esc: cancel             R: reselect     |   |   |  |
//!      |  v                  <----------------------+   |   |  |
//!                                   marker, area, edit  |   |  | text tool click,
//!                                         v             |   |  | text double-click
//!                                       Popup ----------+   |  v
//!                                    (Enter, Esc, buttons)  Text
//!                                                       (Enter, Esc, press outside)
//! ```
//!
//! Annotating ends in Done: Enter copies the report with the image, Ctrl+C
//! the image alone.
//!
//! All geometry is in output-local device pixels. Pointer commands carry the
//! layout's answer to "what is under this point" (a Hit), so the session never
//! measures text or places chrome itself.

use crate::field::TextField;
use crate::platform::geom::{Point, Rect, logical_to_device};
use crate::style::{Size, Style, Swatch, Tool};

/// The logical distance a press may travel and still count as a click.
const CLICK_SLOP: f64 = 4.0;

/// What a finish hands to the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    /// The PNG alone: nothing is saved and there is no report.
    Image,
    /// The text report and the PNG, which is also saved to a file the report
    /// names.
    Report,
}

impl Finish {
    pub fn name(self) -> &'static str {
        match self {
            Finish::Image => "image",
            Finish::Report => "report",
        }
    }
}

/// A window the compositor reported, as the session needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRef {
    pub app_id: String,
    pub title: Option<String>,
}

/// A window on one output, in that output's device pixels (not clipped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickWindow {
    pub rect: Rect,
    pub window: WindowRef,
}

/// One output as the session sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// Position and size in the global logical space.
    pub logical: Rect,
    /// Device pixel size, which is the capture's size.
    pub width: i32,
    pub height: i32,
    /// Device pixels per logical pixel.
    pub s: f64,
    /// Visible windows, topmost first.
    pub windows: Vec<PickWindow>,
}

impl Output {
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// A logical length in device pixels on this output.
    pub fn px(&self, logical: f64) -> i32 {
        logical_to_device(logical, self.s)
    }

    /// The topmost window containing the point.
    pub fn window_at(&self, p: Point) -> Option<&PickWindow> {
        self.windows.iter().find(|w| w.rect.contains(p.x, p.y))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub output: usize,
    pub rect: Rect,
    /// Set when the selection was taken by clicking a window, and cleared
    /// once a resize changes it.
    pub window: Option<WindowRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Marker(Point),
    Area(Rect),
}

/// A numbered comment: a marker or an area. Its number is its index plus one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub target: Target,
    pub comment: String,
    pub window: Option<WindowRef>,
    seq: u32,
}

impl Annotation {
    #[cfg(test)]
    pub fn for_test(target: Target, comment: &str, window: Option<WindowRef>) -> Self {
        Self {
            target,
            comment: comment.into(),
            window,
            seq: 0,
        }
    }

    /// The center of the marker or the area's badge.
    pub fn badge_center(&self) -> Point {
        match self.target {
            Target::Marker(p) => p,
            Target::Area(r) => Point::new(r.x, r.y),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// The head is at to.
    Arrow {
        from: Point,
        to: Point,
    },
    Line {
        from: Point,
        to: Point,
    },
    /// at is the top-left of the text's box.
    Text {
        at: Point,
        text: String,
    },
}

/// A drawn shape: part of the picture, unnumbered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    pub shape: Shape,
    pub style: Style,
    seq: u32,
}

impl Drawing {
    #[cfg(test)]
    pub fn for_test(shape: Shape, style: Style) -> Self {
        Self {
            shape,
            style,
            seq: 0,
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.shape, Shape::Text { .. })
    }

    pub fn text(&self) -> &str {
        match &self.shape {
            Shape::Text { text, .. } => text,
            _ => "",
        }
    }
}

/// An end of an arrow or a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    From,
    To,
}

/// Something placed on the selection: a comment (marker or area) or a
/// drawing, by its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    Annotation(usize),
    Drawing(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Select,
    Comment,
    Arrow,
    Line,
    Text,
    Color,
    Size,
    Outline,
    Eye,
    Crop,
    Trash,
    /// Finish with the image alone.
    Image,
    /// Finish with the report and the image.
    Copy,
    Cancel,
}

impl Button {
    pub fn name(self) -> &'static str {
        match self {
            Button::Select => "select",
            Button::Comment => "comment",
            Button::Arrow => "arrow",
            Button::Line => "line",
            Button::Text => "text",
            Button::Color => "color",
            Button::Size => "size",
            Button::Outline => "outline",
            Button::Eye => "eye",
            Button::Crop => "crop",
            Button::Trash => "trash",
            Button::Image => "image",
            Button::Copy => "copy",
            Button::Cancel => "cancel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoverKind {
    Color,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Swatch(Swatch),
    Size(Size),
}

impl Choice {
    pub fn name(self) -> &'static str {
        match self {
            Choice::Swatch(s) => s.name(),
            Choice::Size(s) => s.name(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupButton {
    Cancel,
    /// Add a new comment or save an edited one.
    Confirm,
    Delete,
}

impl PopupButton {
    pub fn name(self) -> &'static str {
        match self {
            PopupButton::Cancel => "cancel",
            PopupButton::Confirm => "confirm",
            PopupButton::Delete => "delete",
        }
    }
}

/// A side or corner of the selection, which a drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Grip {
    pub fn name(self) -> &'static str {
        match self {
            Grip::Top => "top",
            Grip::Bottom => "bottom",
            Grip::Left => "left",
            Grip::Right => "right",
            Grip::TopLeft => "top-left",
            Grip::TopRight => "top-right",
            Grip::BottomLeft => "bottom-left",
            Grip::BottomRight => "bottom-right",
        }
    }

    /// The grip that moves the given edges, if any moves.
    pub fn of(left: bool, right: bool, top: bool, bottom: bool) -> Option<Self> {
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => Grip::TopLeft,
            (_, true, true, _) => Grip::TopRight,
            (true, _, _, true) => Grip::BottomLeft,
            (_, true, _, true) => Grip::BottomRight,
            (true, ..) => Grip::Left,
            (_, true, ..) => Grip::Right,
            (_, _, true, _) => Grip::Top,
            (.., true) => Grip::Bottom,
            _ => return None,
        })
    }

    fn left(self) -> bool {
        matches!(self, Grip::Left | Grip::TopLeft | Grip::BottomLeft)
    }

    fn right(self) -> bool {
        matches!(self, Grip::Right | Grip::TopRight | Grip::BottomRight)
    }

    fn top(self) -> bool {
        matches!(self, Grip::Top | Grip::TopLeft | Grip::TopRight)
    }

    fn bottom(self) -> bool {
        matches!(self, Grip::Bottom | Grip::BottomLeft | Grip::BottomRight)
    }
}

/// What the layout found under a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hit {
    /// Outside the selection, or inert.
    #[default]
    Nothing,
    /// Empty space inside the selection.
    Selection,
    Toolbar(Button),
    Choice(Choice),
    /// A marker's disc or an area's number badge.
    Annotation(usize),
    Drawing(usize),
    /// The band along a text's frame, which moves the text.
    TextEdge(usize),
    Handle(usize, End),
    /// A side or corner of the selection.
    Grip(Grip),
    /// The button that deletes a hovered text drawing.
    DeleteText(usize),
    PopupButton(PopupButton),
    /// The popup's text field.
    PopupField,
    /// The text drawing being edited.
    TextBox,
}

/// A pointer event as the app delivers it: where, and what the layout found
/// there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub output: usize,
    /// Output-local device pixels, unrounded.
    pub x: f64,
    pub y: f64,
    pub hit: Hit,
    /// The byte offset nearest the point in the text the pointer can edit: the
    /// popup field, the text being edited, or a text drawing under it.
    pub text_offset: Option<usize>,
    pub shift: bool,
}

/// A text field edit, from a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldEdit {
    Insert(String),
    Backspace,
    Delete,
    DeleteWordBack,
    DeleteWordForward,
    Left { extend: bool },
    Right { extend: bool },
    WordLeft { extend: bool },
    WordRight { extend: bool },
    Home { extend: bool },
    End { extend: bool },
    SelectAll,
    Paste,
}

/// What a key means, decided by the keymap for the session's key mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Enter: the whole output while selecting, Done with the report while
    /// annotating, the default button in a field.
    Enter,
    /// Ctrl+C: Done with the image alone while annotating.
    Copy,
    Escape,
    Reselect,
    ToggleMarkers,
    Undo,
    /// The Delete key: the selected drawing, or everything.
    Delete,
    /// Backspace: the selected drawing.
    Backspace,
    Tool(Tool),
    Swatch(Swatch),
    SizeStep {
        up: bool,
    },
    ToggleOutline,
    Field(FieldEdit),
}

/// Whether keys are shortcuts or typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMode {
    Shortcuts,
    Field,
}

/// Where a press falls in a run of presses close in time and place. A text
/// field places the caret, selects the word or selects all the text; the
/// run stays at Triple past three presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clicks {
    Single,
    Double,
    Triple,
}

impl Clicks {
    /// What the next press in the run is.
    pub fn next(self) -> Self {
        match self {
            Clicks::Single => Clicks::Double,
            Clicks::Double | Clicks::Triple => Clicks::Triple,
        }
    }

    /// Whether this press repeats the one before: a double or a triple
    /// click opens a comment or edits a text.
    fn repeated(self) -> bool {
        self != Clicks::Single
    }

    /// What a click selects in a field: the caret at offset, extended from
    /// the anchor when extend is set, the word there, or all the text.
    fn apply(self, field: &mut TextField, offset: usize, extend: bool) {
        match self {
            Clicks::Single => field.place(offset, extend),
            Clicks::Double => field.select_word_at(offset),
            Clicks::Triple => field.select_all(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Motion(PointerEvent),
    /// The pointer left every surface.
    Leave,
    Press {
        ev: PointerEvent,
        clicks: Clicks,
    },
    Release(PointerEvent),
    Key(Action),
    /// Ctrl went down or came up. While selecting it shows the window
    /// under the pointer and a click picks it; while annotating it makes the
    /// selection one handle that a drag moves.
    Ctrl(bool),
    /// Text read from the clipboard after a paste request.
    Pasted(String),
}

/// What the app must do after a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    /// Export, copy and exit.
    Done(Finish),
    /// Leave without touching the clipboard.
    Cancel,
    /// Read the clipboard's text and send it back as Pasted.
    Paste,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupMode {
    New,
    Edit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
    pub index: usize,
    pub mode: PopupMode,
    pub field: TextField,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub index: usize,
    pub field: TextField,
    /// The text before editing; None for a new text.
    original: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Selecting,
    Annotating,
    Popup(Popup),
    Text(TextEdit),
}

impl Phase {
    pub fn name(&self) -> &'static str {
        match self {
            Phase::Selecting => "selecting",
            Phase::Annotating => "annotating",
            Phase::Popup(_) => "editing",
            Phase::Text(_) => "text",
        }
    }
}

/// Something being drawn that is not yet part of the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provisional {
    /// A selection being dragged.
    Select {
        output: usize,
        rect: Rect,
    },
    Area(Rect),
    Stroke {
        tool: Tool,
        from: Point,
        to: Point,
    },
    /// The Select tool's rubber band.
    Marquee(Rect),
}

/// The pointer's last known position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub output: usize,
    pub x: f64,
    pub y: f64,
}

/// A press in progress, from the press to its release.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    /// Dragging a selection. dragging turns on once the pointer has moved
    /// the click slop from the press and stays on.
    Select {
        output: usize,
        start: Point,
        end: Point,
        dragging: bool,
    },
    /// The Comment tool: a click makes a marker, a drag an area.
    Comment {
        start: Point,
        end: Point,
        dragging: bool,
    },
    Stroke {
        tool: Tool,
        start: Point,
        end: Point,
    },
    /// Moving a drawing by the pointer's travel from grab, of which offset
    /// has been applied.
    Move {
        index: usize,
        grab: Point,
        offset: (i32, i32),
    },
    Handle {
        index: usize,
        end: End,
    },
    /// Moving the selection's edges: the press point and the selection at
    /// the press, both in the selection output's pixels.
    Resize {
        grip: Grip,
        start: Point,
        from: Rect,
    },
    /// Moving the whole selection, from the press point and the selection
    /// at the press.
    MoveSelection {
        start: Point,
        from: Rect,
    },
    /// A press on something a click opens and a drag moves. Nothing moves
    /// until the pointer has gone the click slop from grab; offset is the
    /// travel applied since.
    Grab {
        what: Grabbed,
        grab: Point,
        offset: (i32, i32),
        moved: bool,
    },
    /// The Select tool's rubber band from start to end. dragging turns on
    /// past the click slop; add keeps what the group held at the press.
    Marquee {
        start: Point,
        end: Point,
        dragging: bool,
        add: bool,
    },
    /// Moving the group by the pointer's travel from grab, of which offset
    /// has been applied. item is the sequence number of what the press was
    /// on; a release that never moved narrows the group to it.
    MoveGroup {
        item: u32,
        grab: Point,
        offset: (i32, i32),
        moved: bool,
    },
    /// A press on a text's delete button, which acts on release over it.
    DeleteText(usize),
    Button(Button),
    Choice(Choice),
    PopupButton(PopupButton),
    /// Dragging a selection in the popup field or the text being edited,
    /// from the press position. The selection follows only once the pointer
    /// leaves that spot, so the word or text a double or triple click
    /// selected survives its release.
    FieldSelect {
        x: f64,
        y: f64,
    },
    /// A press that only closed a popover or finished a text.
    Consumed,
}

/// What a Grab holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grabbed {
    /// A marker or an area; a click opens its comment.
    Annotation { index: usize },
    /// A text in the Text tool; a click edits it with the caret at offset.
    Text { index: usize, offset: Option<usize> },
}

impl Grabbed {
    fn placed(self) -> Placed {
        match self {
            Grabbed::Annotation { index } => Placed::Annotation(index),
            Grabbed::Text { index, .. } => Placed::Drawing(index),
        }
    }
}

pub struct Session {
    outputs: Vec<Output>,
    phase: Phase,
    selection: Option<Selection>,
    annotations: Vec<Annotation>,
    drawings: Vec<Drawing>,
    tool: Tool,
    style: Style,
    selected: Option<usize>,
    /// What the Select tool picked, by sequence number, so removing one
    /// thing leaves the rest of the group as it was.
    group: Vec<u32>,
    popover: Option<PopoverKind>,
    markers_hidden: bool,
    pointer: Option<Pointer>,
    hover: Hit,
    ctrl: bool,
    gesture: Option<Gesture>,
    next_seq: u32,
}

impl Session {
    pub fn new(outputs: Vec<Output>) -> Self {
        Self {
            outputs,
            phase: Phase::Selecting,
            selection: None,
            annotations: Vec::new(),
            drawings: Vec::new(),
            tool: Tool::Comment,
            style: Style::default(),
            selected: None,
            group: Vec::new(),
            popover: None,
            markers_hidden: false,
            pointer: None,
            hover: Hit::Nothing,
            ctrl: false,
            gesture: None,
            next_seq: 0,
        }
    }

    pub fn output(&self, i: usize) -> Option<&Output> {
        self.outputs.get(i)
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The grip being dragged.
    pub fn resizing(&self) -> Option<Grip> {
        match self.gesture? {
            Gesture::Resize { grip, .. } => Some(grip),
            _ => None,
        }
    }

    pub fn moving_selection(&self) -> bool {
        matches!(self.gesture, Some(Gesture::MoveSelection { .. }))
    }

    /// Whether a press is held, from the press to its release.
    pub fn pressing(&self) -> bool {
        self.gesture.is_some()
    }

    /// While annotating with Ctrl held, the whole selection is one handle:
    /// a press anywhere inside it moves it.
    pub fn selection_is_handle(&self) -> bool {
        self.ctrl && self.phase == Phase::Annotating
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn style(&self) -> Style {
        self.style
    }

    /// The selected drawing; while a text is edited, that text.
    pub fn selected(&self) -> Option<usize> {
        match &self.phase {
            Phase::Text(edit) => Some(edit.index),
            _ => self.selected,
        }
    }

    /// Whether p is in the group, or, while a rubber band is dragged, will
    /// be once it is let go.
    pub fn in_group(&self, p: Placed) -> bool {
        match self.gesture {
            Some(Gesture::Marquee {
                start,
                end,
                dragging: true,
                add,
            }) => {
                self.encloses(Rect::from_corners(start.x, start.y, end.x, end.y), p)
                    || (add && self.grouped(p))
            }
            _ => self.grouped(p),
        }
    }

    /// How many things the group holds.
    pub fn group_len(&self) -> usize {
        self.group.len()
    }

    pub fn popover(&self) -> Option<PopoverKind> {
        self.popover
    }

    pub fn markers_hidden(&self) -> bool {
        self.markers_hidden
    }

    pub fn pointer(&self) -> Option<Pointer> {
        self.pointer
    }

    pub fn hover(&self) -> Hit {
        self.hover
    }

    pub fn key_mode(&self) -> KeyMode {
        match self.phase {
            Phase::Popup(_) | Phase::Text(_) => KeyMode::Field,
            Phase::Selecting | Phase::Annotating => KeyMode::Shortcuts,
        }
    }

    /// The window under the pointer while selecting with Ctrl held, unless
    /// a press is held.
    pub fn hover_window(&self) -> Option<(usize, &PickWindow)> {
        if self.phase != Phase::Selecting || !self.ctrl || self.gesture.is_some() {
            return None;
        }
        let p = self.pointer?;
        let out = self.outputs.get(p.output)?;
        let w = out.window_at(Point::new(p.x.floor() as i32, p.y.floor() as i32))?;
        Some((p.output, w))
    }

    /// The text field taking keys, if any.
    pub fn field(&self) -> Option<&TextField> {
        match &self.phase {
            Phase::Popup(p) => Some(&p.field),
            Phase::Text(t) => Some(&t.field),
            _ => None,
        }
    }

    /// Whether a selection drag has moved past the click slop. The bar at
    /// the top of the screen goes away from then until the release.
    pub fn dragging_selection(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Select { dragging: true, .. }))
    }

    pub fn provisional(&self) -> Option<Provisional> {
        match self.gesture? {
            Gesture::Select {
                output, start, end, ..
            } => Some(Provisional::Select {
                output,
                rect: Rect::from_corners(start.x, start.y, end.x, end.y),
            }),
            Gesture::Comment {
                start,
                end,
                dragging: true,
            } => Some(Provisional::Area(Rect::from_corners(
                start.x, start.y, end.x, end.y,
            ))),
            Gesture::Stroke { tool, start, end } => Some(Provisional::Stroke {
                tool,
                from: start,
                to: end,
            }),
            Gesture::Marquee {
                start,
                end,
                dragging: true,
                ..
            } => Some(Provisional::Marquee(Rect::from_corners(
                start.x, start.y, end.x, end.y,
            ))),
            _ => None,
        }
    }

    pub fn apply(&mut self, cmd: Command) -> Outcome {
        match cmd {
            Command::Motion(ev) => {
                self.motion(ev);
                Outcome::Continue
            }
            Command::Leave => {
                self.pointer = None;
                self.hover = Hit::Nothing;
                Outcome::Continue
            }
            Command::Press { ev, clicks } => self.press(ev, clicks),
            Command::Release(ev) => self.release(ev),
            Command::Key(action) => self.key(action),
            Command::Ctrl(held) => {
                self.ctrl = held;
                Outcome::Continue
            }
            Command::Pasted(text) => {
                self.edit_field(FieldEdit::Insert(text));
                Outcome::Continue
            }
        }
    }

    fn click_slop(&self, output: usize) -> i32 {
        self.outputs
            .get(output)
            .map_or(4, |o| o.px(CLICK_SLOP).max(1))
    }

    /// The pointer position in another output's device pixels, through the
    /// global logical space.
    fn point_on(&self, ev: &PointerEvent, target: usize) -> Option<(f64, f64)> {
        if ev.output == target {
            return Some((ev.x, ev.y));
        }
        let from = self.outputs.get(ev.output)?;
        let to = self.outputs.get(target)?;
        let gx = ev.x / from.s + f64::from(from.logical.x);
        let gy = ev.y / from.s + f64::from(from.logical.y);
        Some((
            (gx - f64::from(to.logical.x)) * to.s,
            (gy - f64::from(to.logical.y)) * to.s,
        ))
    }

    /// The pointer clamped into the selection, in its output's pixels. The
    /// selection's right and bottom edges are reachable.
    fn in_selection(&self, ev: &PointerEvent) -> Option<Point> {
        let sel = self.selection.as_ref()?;
        let (x, y) = self.point_on(ev, sel.output)?;
        let (x, y) = sel.rect.clamp_point(x.floor() as i32, y.floor() as i32);
        Some(Point::new(x, y))
    }

    /// The pointer in the selection output's pixels, unclamped.
    fn on_selection_output(&self, ev: &PointerEvent) -> Option<Point> {
        let sel = self.selection.as_ref()?;
        let (x, y) = self.point_on(ev, sel.output)?;
        Some(Point::new(x.floor() as i32, y.floor() as i32))
    }

    fn motion(&mut self, ev: PointerEvent) {
        self.pointer = Some(Pointer {
            output: ev.output,
            x: ev.x,
            y: ev.y,
        });
        self.hover = ev.hit;
        let Some(gesture) = self.gesture else {
            return;
        };
        match gesture {
            Gesture::Select {
                output,
                start,
                dragging,
                ..
            } => {
                let Some(out) = self.outputs.get(output) else {
                    return;
                };
                let bounds = out.bounds();
                if let Some((x, y)) = self.point_on(&ev, output) {
                    let (x, y) = bounds.clamp_point(x.floor() as i32, y.floor() as i32);
                    let slop = self.click_slop(output);
                    let moved = (x - start.x).abs() >= slop || (y - start.y).abs() >= slop;
                    self.gesture = Some(Gesture::Select {
                        output,
                        start,
                        end: Point::new(x, y),
                        dragging: dragging || moved,
                    });
                }
            }
            Gesture::Comment {
                start, dragging, ..
            } => {
                let Some(end) = self.in_selection(&ev) else {
                    return;
                };
                let slop = self.selection_slop();
                let moved = (end.x - start.x).abs() >= slop || (end.y - start.y).abs() >= slop;
                self.gesture = Some(Gesture::Comment {
                    start,
                    end,
                    dragging: dragging || moved,
                });
            }
            Gesture::Stroke { tool, start, .. } => {
                let Some(end) = self.in_selection(&ev) else {
                    return;
                };
                let end = if ev.shift { self.snap(start, end) } else { end };
                self.gesture = Some(Gesture::Stroke { tool, start, end });
            }
            Gesture::Marquee {
                start,
                dragging,
                add,
                ..
            } => {
                let Some(end) = self.in_selection(&ev) else {
                    return;
                };
                let slop = self.selection_slop();
                let moved = (end.x - start.x).abs() >= slop || (end.y - start.y).abs() >= slop;
                self.gesture = Some(Gesture::Marquee {
                    start,
                    end,
                    dragging: dragging || moved,
                    add,
                });
            }
            Gesture::MoveGroup {
                item,
                grab,
                offset,
                moved,
            } => {
                let Some(p) = self.in_selection(&ev) else {
                    return;
                };
                let slop = self.selection_slop();
                let moved = moved || (p.x - grab.x).abs() >= slop || (p.y - grab.y).abs() >= slop;
                let offset = if moved {
                    self.move_where(|s, q| s.grouped(q), grab, offset, p)
                } else {
                    offset
                };
                self.gesture = Some(Gesture::MoveGroup {
                    item,
                    grab,
                    offset,
                    moved,
                });
            }
            Gesture::Move {
                index,
                grab,
                offset,
            } => {
                let Some(p) = self.in_selection(&ev) else {
                    return;
                };
                let one = Placed::Drawing(index);
                let offset = self.move_where(|_, q| q == one, grab, offset, p);
                self.gesture = Some(Gesture::Move {
                    index,
                    grab,
                    offset,
                });
            }
            Gesture::Handle { index, end } => {
                let Some(p) = self.in_selection(&ev) else {
                    return;
                };
                self.drag_handle(index, end, p, ev.shift);
            }
            Gesture::Resize { grip, start, from } => {
                let Some(p) = self.on_selection_output(&ev) else {
                    return;
                };
                self.resize(grip, start, from, p);
            }
            Gesture::MoveSelection { start, from } => {
                let Some(p) = self.on_selection_output(&ev) else {
                    return;
                };
                self.move_selection(start, from, p);
            }
            Gesture::Grab {
                what,
                grab,
                offset,
                moved,
            } => {
                let Some(p) = self.in_selection(&ev) else {
                    return;
                };
                let slop = self.selection_slop();
                let moved = moved || (p.x - grab.x).abs() >= slop || (p.y - grab.y).abs() >= slop;
                let offset = if moved {
                    if let Grabbed::Text { index, .. } = what {
                        self.select_drawing(index);
                    }
                    let one = what.placed();
                    self.move_where(|_, q| q == one, grab, offset, p)
                } else {
                    offset
                };
                self.gesture = Some(Gesture::Grab {
                    what,
                    grab,
                    offset,
                    moved,
                });
            }
            Gesture::FieldSelect { x, y } => {
                if (ev.x, ev.y) == (x, y) {
                    return;
                }
                if let Some(offset) = ev.text_offset {
                    self.with_field(|f| f.place(offset, true));
                }
            }
            Gesture::Button(_)
            | Gesture::DeleteText(_)
            | Gesture::Choice(_)
            | Gesture::PopupButton(_)
            | Gesture::Consumed => {}
        }
    }

    fn selection_slop(&self) -> i32 {
        self.click_slop(self.selection.as_ref().map_or(0, |s| s.output))
    }

    fn press(&mut self, ev: PointerEvent, clicks: Clicks) -> Outcome {
        self.pointer = Some(Pointer {
            output: ev.output,
            x: ev.x,
            y: ev.y,
        });
        self.hover = ev.hit;
        if self.gesture.is_some() {
            return Outcome::Continue;
        }
        match self.phase {
            Phase::Selecting => self.press_selecting(&ev),
            Phase::Annotating => self.press_annotating(&ev, clicks),
            Phase::Popup(_) => self.press_popup(&ev, clicks),
            Phase::Text(_) => self.press_text(&ev, clicks),
        }
        Outcome::Continue
    }

    fn press_selecting(&mut self, ev: &PointerEvent) {
        let Some(out) = self.outputs.get(ev.output) else {
            return;
        };
        let (x, y) = out
            .bounds()
            .clamp_point(ev.x.floor() as i32, ev.y.floor() as i32);
        let p = Point::new(x, y);
        self.gesture = Some(Gesture::Select {
            output: ev.output,
            start: p,
            end: p,
            dragging: false,
        });
    }

    /// A press while a popover is open closes it, unless it picks from it or
    /// presses a toolbar button.
    fn press_chrome(&mut self, ev: &PointerEvent) -> bool {
        match ev.hit {
            Hit::Toolbar(b) => {
                self.gesture = Some(Gesture::Button(b));
                true
            }
            Hit::Choice(c) => {
                self.gesture = Some(Gesture::Choice(c));
                true
            }
            _ if self.popover.is_some() => {
                self.popover = None;
                self.gesture = Some(Gesture::Consumed);
                true
            }
            _ => false,
        }
    }

    fn press_annotating(&mut self, ev: &PointerEvent, clicks: Clicks) {
        if self.press_chrome(ev) {
            return;
        }
        if self.selection_is_handle() && ev.hit == Hit::Selection {
            if let (Some(start), Some(from)) = (
                self.on_selection_output(ev),
                self.selection.as_ref().map(|s| s.rect),
            ) {
                self.selected = None;
                self.gesture = Some(Gesture::MoveSelection { start, from });
            }
            return;
        }
        match ev.hit {
            Hit::DeleteText(i) => {
                self.gesture = Some(Gesture::DeleteText(i));
            }
            Hit::Handle(index, end) => {
                self.selected = Some(index);
                self.gesture = Some(Gesture::Handle { index, end });
            }
            Hit::Grip(grip) => {
                let (Some(start), Some(from)) = (
                    self.on_selection_output(ev),
                    self.selection.as_ref().map(|s| s.rect),
                ) else {
                    return;
                };
                self.gesture = Some(Gesture::Resize { grip, start, from });
            }
            Hit::Annotation(_) | Hit::Drawing(_) | Hit::TextEdge(_)
                if self.tool == Tool::Select =>
            {
                self.press_item(ev, clicks);
            }
            Hit::Annotation(i) => {
                let Some(grab) = self.in_selection(ev) else {
                    return;
                };
                self.selected = None;
                self.gesture = Some(Gesture::Grab {
                    what: Grabbed::Annotation { index: i },
                    grab,
                    offset: (0, 0),
                    moved: false,
                });
            }
            Hit::Drawing(i) => {
                let is_text = self.drawings.get(i).is_some_and(Drawing::is_text);
                if is_text && clicks.repeated() {
                    self.gesture = Some(Gesture::FieldSelect { x: ev.x, y: ev.y });
                    self.edit_text(i, ev.text_offset, clicks);
                    return;
                }
                let Some(grab) = self.in_selection(ev) else {
                    return;
                };
                if is_text && self.tool == Tool::Text {
                    self.gesture = Some(Gesture::Grab {
                        what: Grabbed::Text {
                            index: i,
                            offset: ev.text_offset,
                        },
                        grab,
                        offset: (0, 0),
                        moved: false,
                    });
                    return;
                }
                self.selected = Some(i);
                self.start_move(i, ev);
            }
            Hit::TextEdge(i) => {
                self.selected = Some(i);
                self.start_move(i, ev);
            }
            Hit::Selection => {
                self.selected = None;
                let Some(p) = self.in_selection(ev) else {
                    return;
                };
                match self.tool {
                    Tool::Select => {
                        self.gesture = Some(Gesture::Marquee {
                            start: p,
                            end: p,
                            dragging: false,
                            add: ev.shift,
                        });
                    }
                    Tool::Comment => {
                        self.gesture = Some(Gesture::Comment {
                            start: p,
                            end: p,
                            dragging: false,
                        });
                    }
                    Tool::Arrow | Tool::Line => {
                        self.gesture = Some(Gesture::Stroke {
                            tool: self.tool,
                            start: p,
                            end: p,
                        });
                    }
                    Tool::Text => {
                        self.gesture = Some(Gesture::Consumed);
                        self.new_text(p);
                    }
                }
            }
            _ => {
                self.selected = None;
            }
        }
    }

    /// A press on something in the Select tool. Shift adds it to the group
    /// or takes it out. Otherwise a group it is not in becomes it alone, and
    /// a drag moves the group. A double-click opens a comment or edits a
    /// text, as in the other tools.
    fn press_item(&mut self, ev: &PointerEvent, clicks: Clicks) {
        let item = match ev.hit {
            Hit::Annotation(i) => Placed::Annotation(i),
            Hit::Drawing(i) | Hit::TextEdge(i) => Placed::Drawing(i),
            _ => return,
        };
        if clicks.repeated() {
            match item {
                Placed::Annotation(i) => {
                    self.gesture = Some(Gesture::Consumed);
                    self.open_popup(i, PopupMode::Edit);
                    return;
                }
                Placed::Drawing(i)
                    if ev.hit == Hit::Drawing(i)
                        && self.drawings.get(i).is_some_and(Drawing::is_text) =>
                {
                    self.gesture = Some(Gesture::FieldSelect { x: ev.x, y: ev.y });
                    self.edit_text(i, ev.text_offset, clicks);
                    return;
                }
                Placed::Drawing(_) => {}
            }
        }
        let (Some(seq), Some(grab)) = (self.seq_of(item), self.in_selection(ev)) else {
            return;
        };
        if ev.shift {
            match self.group.iter().position(|&s| s == seq) {
                Some(i) => {
                    self.group.remove(i);
                }
                None => self.group.push(seq),
            }
            self.gesture = Some(Gesture::Consumed);
            return;
        }
        if !self.group.contains(&seq) {
            self.group.clear();
            self.group.push(seq);
        }
        self.gesture = Some(Gesture::MoveGroup {
            item: seq,
            grab,
            offset: (0, 0),
            moved: false,
        });
    }

    fn press_popup(&mut self, ev: &PointerEvent, clicks: Clicks) {
        match ev.hit {
            Hit::PopupButton(b) => self.gesture = Some(Gesture::PopupButton(b)),
            Hit::PopupField => {
                if let Some(offset) = ev.text_offset {
                    self.gesture = Some(Gesture::FieldSelect { x: ev.x, y: ev.y });
                    self.click_field(offset, clicks, ev.shift);
                }
            }
            // The popup is modal: everything else is ignored.
            _ => self.gesture = Some(Gesture::Consumed),
        }
    }

    fn press_text(&mut self, ev: &PointerEvent, clicks: Clicks) {
        if self.press_chrome(ev) {
            return;
        }
        // The edge of the text being edited moves it, and typing goes on.
        if let (Hit::TextEdge(i), Phase::Text(edit)) = (ev.hit, &self.phase)
            && edit.index == i
        {
            self.start_move(i, ev);
            return;
        }
        if ev.hit == Hit::TextBox {
            if let Some(offset) = ev.text_offset {
                self.gesture = Some(Gesture::FieldSelect { x: ev.x, y: ev.y });
                self.click_field(offset, clicks, ev.shift);
            }
            return;
        }
        // A press anywhere else finishes the text and does nothing more.
        self.gesture = Some(Gesture::Consumed);
        self.commit_text();
    }

    fn click_field(&mut self, offset: usize, clicks: Clicks, shift: bool) {
        self.with_field(|f| clicks.apply(f, offset, shift));
    }

    fn release(&mut self, ev: PointerEvent) -> Outcome {
        self.motion(ev);
        let Some(gesture) = self.gesture.take() else {
            return Outcome::Continue;
        };
        match gesture {
            Gesture::Select {
                output, start, end, ..
            } => {
                self.finish_select(output, start, end);
                Outcome::Continue
            }
            Gesture::Comment {
                start,
                end,
                dragging,
            } => {
                if !dragging {
                    self.add_annotation(Target::Marker(start), start);
                } else {
                    let rect = Rect::from_corners(start.x, start.y, end.x, end.y);
                    let slop = self.selection_slop();
                    if rect.w >= slop && rect.h >= slop {
                        let center = Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
                        self.add_annotation(Target::Area(rect), center);
                    }
                }
                Outcome::Continue
            }
            Gesture::Stroke { tool, start, end } => {
                let slop = self.selection_slop();
                if (end.x - start.x).abs().max((end.y - start.y).abs()) >= slop {
                    let shape = match tool {
                        Tool::Arrow => Shape::Arrow {
                            from: start,
                            to: end,
                        },
                        _ => Shape::Line {
                            from: start,
                            to: end,
                        },
                    };
                    let index = self.drawings.len();
                    self.push_drawing(shape);
                    self.select_drawing(index);
                }
                Outcome::Continue
            }
            Gesture::Button(b) => {
                if ev.hit == Hit::Toolbar(b) {
                    self.button(b)
                } else {
                    Outcome::Continue
                }
            }
            Gesture::Choice(c) => {
                if ev.hit == Hit::Choice(c) {
                    match c {
                        Choice::Swatch(s) => self.set_style(|st| st.color = s),
                        Choice::Size(s) => self.set_style(|st| st.size = s),
                    }
                    self.popover = None;
                }
                Outcome::Continue
            }
            Gesture::PopupButton(b) => {
                if ev.hit == Hit::PopupButton(b) {
                    self.popup_button(b);
                }
                Outcome::Continue
            }
            Gesture::Grab { what, moved, .. } => {
                match (what, moved) {
                    (Grabbed::Annotation { index, .. }, false) => {
                        self.open_popup(index, PopupMode::Edit);
                    }
                    (Grabbed::Annotation { index, .. }, true) => self.rewindow(index),
                    (Grabbed::Text { index, offset, .. }, false) => {
                        self.edit_text(index, offset, Clicks::Single);
                    }
                    (Grabbed::Text { .. }, true) => {}
                }
                Outcome::Continue
            }
            Gesture::DeleteText(i) => {
                if ev.hit == Hit::DeleteText(i) {
                    self.remove_drawing(i);
                }
                Outcome::Continue
            }
            Gesture::MoveSelection { .. } => {
                self.rewindow_all();
                Outcome::Continue
            }
            Gesture::Marquee {
                start,
                end,
                dragging,
                add,
            } => {
                if !add {
                    self.group.clear();
                }
                if dragging {
                    let rect = Rect::from_corners(start.x, start.y, end.x, end.y);
                    for p in every_placed(self.annotations.len(), self.drawings.len()) {
                        if self.encloses(rect, p)
                            && let Some(seq) = self.seq_of(p)
                            && !self.group.contains(&seq)
                        {
                            self.group.push(seq);
                        }
                    }
                }
                Outcome::Continue
            }
            Gesture::MoveGroup { item, moved, .. } => {
                // A click narrows the group to what it pressed, unless a key
                // took that out of the group in the meantime.
                if moved {
                    self.rewindow_all();
                } else if self.group.contains(&item) {
                    self.group.clear();
                    self.group.push(item);
                }
                Outcome::Continue
            }
            Gesture::Move { .. }
            | Gesture::Handle { .. }
            | Gesture::Resize { .. }
            | Gesture::FieldSelect { .. }
            | Gesture::Consumed => Outcome::Continue,
        }
    }

    fn finish_select(&mut self, output: usize, start: Point, end: Point) {
        let rect = Rect::from_corners(start.x, start.y, end.x, end.y);
        let slop = self.click_slop(output);
        if rect.w >= slop && rect.h >= slop {
            self.select(output, rect, None);
            return;
        }
        let Some(out) = self.outputs.get(output).filter(|_| self.ctrl) else {
            return;
        };
        if let Some(w) = out.window_at(start) {
            let rect = w.rect.intersect(&out.bounds());
            if !rect.is_empty() {
                let window = Some(w.window.clone());
                self.select(output, rect, window);
            }
        }
    }

    /// Take the selection and start annotating it.
    fn select(&mut self, output: usize, rect: Rect, window: Option<WindowRef>) {
        self.selection = Some(Selection {
            output,
            rect,
            window,
        });
        self.phase = Phase::Annotating;
    }

    fn select_whole_output(&mut self) {
        let output = self
            .pointer
            .map_or(0, |p| p.output)
            .min(self.outputs.len().saturating_sub(1));
        if let Some(out) = self.outputs.get(output) {
            let rect = out.bounds();
            self.select(output, rect, None);
        }
    }

    fn window_at(&self, p: Point) -> Option<WindowRef> {
        let sel = self.selection.as_ref()?;
        let out = self.outputs.get(sel.output)?;
        out.window_at(p).map(|w| w.window.clone())
    }

    fn take_seq(&mut self) -> u32 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    fn add_annotation(&mut self, target: Target, window_point: Point) {
        let window = self.window_at(window_point);
        let seq = self.take_seq();
        self.annotations.push(Annotation {
            target,
            comment: String::new(),
            window,
            seq,
        });
        self.open_popup(self.annotations.len() - 1, PopupMode::New);
    }

    fn open_popup(&mut self, index: usize, mode: PopupMode) {
        let Some(a) = self.annotations.get(index) else {
            return;
        };
        self.popover = None;
        self.phase = Phase::Popup(Popup {
            index,
            mode,
            field: TextField::with_text(&a.comment),
        });
    }

    fn push_drawing(&mut self, shape: Shape) {
        let seq = self.take_seq();
        self.drawings.push(Drawing {
            shape,
            style: self.style,
            seq,
        });
    }

    fn new_text(&mut self, at: Point) {
        let index = self.drawings.len();
        self.push_drawing(Shape::Text {
            at,
            text: String::new(),
        });
        self.selected = None;
        self.popover = None;
        self.phase = Phase::Text(TextEdit {
            index,
            field: TextField::new(),
            original: None,
        });
    }

    fn edit_text(&mut self, index: usize, offset: Option<usize>, clicks: Clicks) {
        let Some(d) = self.drawings.get(index).filter(|d| d.is_text()) else {
            return;
        };
        let text = d.text().to_owned();
        let mut field = TextField::with_text(&text);
        if let Some(offset) = offset {
            clicks.apply(&mut field, offset, false);
        }
        self.selected = None;
        self.popover = None;
        self.phase = Phase::Text(TextEdit {
            index,
            field,
            original: Some(text),
        });
    }

    /// Finish the text being edited. An empty text is removed; anything else
    /// stays selected.
    fn commit_text(&mut self) {
        let Phase::Text(edit) = std::mem::replace(&mut self.phase, Phase::Annotating) else {
            return;
        };
        if edit.field.text().is_empty() {
            self.remove_drawing(edit.index);
        } else {
            self.select_drawing(edit.index);
        }
    }

    /// Make drawing index the one the keys act on: the selected drawing, or
    /// in the Select tool the group.
    fn select_drawing(&mut self, index: usize) {
        if self.tool == Tool::Select {
            self.select_drawing_in_group(index);
        } else {
            self.selected = Some(index);
        }
    }

    fn cancel_text(&mut self) {
        let Phase::Text(edit) = std::mem::replace(&mut self.phase, Phase::Annotating) else {
            return;
        };
        match edit.original {
            None => self.remove_drawing(edit.index),
            Some(original) => {
                if let Some(Drawing {
                    shape: Shape::Text { text, .. },
                    ..
                }) = self.drawings.get_mut(edit.index)
                {
                    *text = original;
                }
                self.select_drawing(edit.index);
            }
        }
    }

    fn with_field(&mut self, f: impl FnOnce(&mut TextField)) {
        match &mut self.phase {
            Phase::Popup(p) => f(&mut p.field),
            Phase::Text(t) => {
                f(&mut t.field);
                if let Some(Drawing {
                    shape: Shape::Text { text, .. },
                    ..
                }) = self.drawings.get_mut(t.index)
                {
                    text.clear();
                    text.push_str(t.field.text());
                }
            }
            Phase::Selecting | Phase::Annotating => {}
        }
    }

    fn edit_field(&mut self, edit: FieldEdit) -> Outcome {
        if edit == FieldEdit::Paste {
            return Outcome::Paste;
        }
        self.with_field(|f| match edit {
            FieldEdit::Insert(s) => f.insert(&s),
            FieldEdit::Backspace => f.backspace(),
            FieldEdit::Delete => f.delete(),
            FieldEdit::DeleteWordBack => f.delete_word_back(),
            FieldEdit::DeleteWordForward => f.delete_word_forward(),
            FieldEdit::Left { extend } => f.left(extend),
            FieldEdit::Right { extend } => f.right(extend),
            FieldEdit::WordLeft { extend } => f.word_left(extend),
            FieldEdit::WordRight { extend } => f.word_right(extend),
            FieldEdit::Home { extend } => f.home(extend),
            FieldEdit::End { extend } => f.end(extend),
            FieldEdit::SelectAll => f.select_all(),
            FieldEdit::Paste => {}
        });
        Outcome::Continue
    }

    fn popup_button(&mut self, b: PopupButton) {
        match b {
            PopupButton::Confirm => self.popup_confirm(),
            PopupButton::Cancel => self.popup_cancel(),
            PopupButton::Delete => {
                if let Phase::Popup(p) = std::mem::replace(&mut self.phase, Phase::Annotating) {
                    self.remove_annotation(p.index);
                }
            }
        }
    }

    fn popup_confirm(&mut self) {
        if let Phase::Popup(p) = std::mem::replace(&mut self.phase, Phase::Annotating)
            && let Some(a) = self.annotations.get_mut(p.index)
        {
            a.comment = p.field.text().to_owned();
        }
    }

    fn popup_cancel(&mut self) {
        if let Phase::Popup(p) = std::mem::replace(&mut self.phase, Phase::Annotating)
            && p.mode == PopupMode::New
        {
            self.remove_annotation(p.index);
        }
    }

    fn remove_annotation(&mut self, index: usize) {
        if index < self.annotations.len() {
            let removed = self.annotations.remove(index);
            self.group.retain(|&s| s != removed.seq);
            self.end_press();
        }
    }

    fn remove_drawing(&mut self, index: usize) {
        if index >= self.drawings.len() {
            return;
        }
        let removed = self.drawings.remove(index);
        self.group.retain(|&s| s != removed.seq);
        self.end_press();
        self.selected = match self.selected {
            Some(s) if s == index => None,
            Some(s) if s > index => Some(s - 1),
            other => other,
        };
    }

    fn clear_all(&mut self) {
        self.annotations.clear();
        self.drawings.clear();
        self.selected = None;
        self.group.clear();
        self.end_press();
    }

    /// Remove everything in the group.
    fn remove_group(&mut self) {
        let group = std::mem::take(&mut self.group);
        self.annotations.retain(|a| !group.contains(&a.seq));
        self.drawings.retain(|d| !group.contains(&d.seq));
        self.selected = None;
        self.end_press();
    }

    fn undo(&mut self) {
        let last_annotation = self.annotations.last().map(|a| a.seq);
        let last_drawing = self.drawings.last().map(|d| d.seq);
        match (last_annotation, last_drawing) {
            (Some(a), Some(d)) if a > d => self.remove_annotation(self.annotations.len() - 1),
            (Some(_), None) => self.remove_annotation(self.annotations.len() - 1),
            (_, Some(_)) => {
                let i = self.drawings.len() - 1;
                self.remove_drawing(i);
            }
            (None, None) => {}
        }
    }

    /// Start moving drawing index with the pointer from the press.
    fn start_move(&mut self, index: usize, ev: &PointerEvent) {
        let Some(grab) = self.in_selection(ev) else {
            return;
        };
        self.gesture = Some(Gesture::Move {
            index,
            grab,
            offset: (0, 0),
        });
    }

    /// A removal shifts the indexes a press in progress may hold, so a
    /// press that holds one ends with it and its release does nothing.
    fn end_press(&mut self) {
        if matches!(
            self.gesture,
            Some(
                Gesture::Move { .. }
                    | Gesture::Handle { .. }
                    | Gesture::Grab { .. }
                    | Gesture::DeleteText(_)
            )
        ) {
            self.gesture = Some(Gesture::Consumed);
        }
    }

    fn reselect(&mut self) {
        self.clear_all();
        self.selection = None;
        self.popover = None;
        self.gesture = None;
        self.phase = Phase::Selecting;
    }

    /// Change the current style, and the selected or edited drawing and the
    /// grouped drawings with it.
    fn set_style(&mut self, change: impl Fn(&mut Style)) {
        change(&mut self.style);
        let selected = self.selected();
        let group = &self.group;
        for (i, d) in self.drawings.iter_mut().enumerate() {
            if restyled(selected, group, i, d) {
                change(&mut d.style);
            }
        }
    }

    /// The outline key. With drawings to act on, it outlines them all unless
    /// all are outlined already, then takes it off them all, so a group of
    /// mixed drawings ends up alike; the style for what comes next follows.
    /// With none, it flips the style.
    fn toggle_outline(&mut self) {
        let selected = self.selected();
        let mut targets = self
            .drawings
            .iter()
            .enumerate()
            .filter(|&(i, d)| restyled(selected, &self.group, i, d))
            .peekable();
        let on = match targets.peek() {
            Some(_) => !targets.all(|(_, d)| d.style.outline),
            None => !self.style.outline,
        };
        self.set_style(|st| st.outline = on);
    }

    /// Hide or show the comments on screen. Hidden comments leave the group,
    /// so it never moves or removes what is not on screen.
    fn toggle_markers(&mut self) {
        self.markers_hidden = !self.markers_hidden;
        if self.markers_hidden {
            let annotations = &self.annotations;
            self.group
                .retain(|&s| !annotations.iter().any(|a| a.seq == s));
        }
    }

    /// Switch tools. The group belongs to the Select tool: leaving it drops
    /// the group and ends a rubber band being dragged, and entering it makes
    /// the selected drawing the group.
    fn set_tool(&mut self, tool: Tool) {
        self.commit_text();
        if tool == Tool::Select {
            if let Some(i) = self.selected.take() {
                self.select_drawing_in_group(i);
            }
        } else {
            self.group.clear();
            if let Some(Gesture::Marquee { .. }) = self.gesture {
                self.gesture = Some(Gesture::Consumed);
            }
        }
        self.tool = tool;
        self.popover = None;
    }

    fn select_drawing_in_group(&mut self, index: usize) {
        if let Some(seq) = self.seq_of(Placed::Drawing(index)) {
            self.group.clear();
            self.group.push(seq);
        }
    }

    fn toggle_popover(&mut self, kind: PopoverKind) {
        self.popover = if self.popover == Some(kind) {
            None
        } else {
            Some(kind)
        };
    }

    fn button(&mut self, b: Button) -> Outcome {
        match b {
            Button::Select => self.set_tool(Tool::Select),
            Button::Comment => self.set_tool(Tool::Comment),
            Button::Arrow => self.set_tool(Tool::Arrow),
            Button::Line => self.set_tool(Tool::Line),
            Button::Text => self.set_tool(Tool::Text),
            Button::Color => self.toggle_popover(PopoverKind::Color),
            Button::Size => self.toggle_popover(PopoverKind::Size),
            Button::Outline => self.toggle_outline(),
            Button::Eye => {
                self.commit_text();
                self.toggle_markers();
            }
            Button::Crop => self.reselect(),
            Button::Trash => {
                self.commit_text();
                self.clear_all();
            }
            Button::Image => {
                self.commit_text();
                return Outcome::Done(Finish::Image);
            }
            Button::Copy => {
                self.commit_text();
                return Outcome::Done(Finish::Report);
            }
            Button::Cancel => return Outcome::Cancel,
        }
        if !matches!(b, Button::Color | Button::Size) {
            self.popover = None;
        }
        Outcome::Continue
    }

    fn key(&mut self, action: Action) -> Outcome {
        match &self.phase {
            Phase::Selecting => match action {
                Action::Enter => self.select_whole_output(),
                Action::Escape => return Outcome::Cancel,
                _ => {}
            },
            Phase::Annotating => return self.key_annotating(action),
            Phase::Popup(_) => match action {
                Action::Enter => self.popup_confirm(),
                Action::Escape => self.popup_cancel(),
                Action::Field(edit) => return self.edit_field(edit),
                _ => {}
            },
            Phase::Text(_) => match action {
                Action::Enter => self.commit_text(),
                Action::Escape => {
                    if self.popover.take().is_none() {
                        self.cancel_text();
                    }
                }
                Action::Field(edit) => return self.edit_field(edit),
                _ => {}
            },
        }
        Outcome::Continue
    }

    fn key_annotating(&mut self, action: Action) -> Outcome {
        match action {
            Action::Enter => {
                self.settle_move();
                return Outcome::Done(Finish::Report);
            }
            Action::Copy => {
                self.settle_move();
                return Outcome::Done(Finish::Image);
            }
            // Escape closes a popover, then lets go of the group, then
            // cancels.
            Action::Escape => {
                if self.popover.take().is_none() {
                    if self.group.is_empty() {
                        return Outcome::Cancel;
                    }
                    self.group.clear();
                }
            }
            Action::Reselect => self.reselect(),
            Action::ToggleMarkers => self.toggle_markers(),
            Action::Undo => self.undo(),
            Action::Delete | Action::Backspace if !self.group.is_empty() => self.remove_group(),
            Action::Delete => match self.selected {
                Some(i) => self.remove_drawing(i),
                None => self.clear_all(),
            },
            Action::Backspace => {
                if let Some(i) = self.selected {
                    self.remove_drawing(i);
                }
            }
            Action::Tool(t) => self.set_tool(t),
            Action::Swatch(s) => self.set_style(|st| st.color = s),
            Action::SizeStep { up } => self.set_style(|st| st.size = st.size.step(up)),
            Action::ToggleOutline => self.toggle_outline(),
            Action::Field(_) => {}
        }
        Outcome::Continue
    }

    /// end snapped to the nearest 45 degree direction from start, shortened
    /// so it stays inside the selection.
    fn snap(&self, start: Point, end: Point) -> Point {
        let Some(sel) = self.selection.as_ref() else {
            return end;
        };
        let dx = f64::from(end.x - start.x);
        let dy = f64::from(end.y - start.y);
        let len = dx.hypot(dy);
        if len < 1.0 {
            return end;
        }
        let step = std::f64::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let (ux, uy) = (angle.cos(), angle.sin());
        let r = sel.rect;
        let mut t = len;
        for (u, p, lo, hi) in [
            (ux, f64::from(start.x), r.x, r.right()),
            (uy, f64::from(start.y), r.y, r.bottom()),
        ] {
            if u > 1e-9 {
                t = t.min((f64::from(hi) - p) / u);
            } else if u < -1e-9 {
                t = t.min((f64::from(lo) - p) / u);
            }
        }
        let t = t.max(0.0);
        Point::new(
            (f64::from(start.x) + ux * t).round() as i32,
            (f64::from(start.y) + uy * t).round() as i32,
        )
    }

    /// A finish during a move: the moved comments take the windows under
    /// their places, as the release would have.
    fn settle_move(&mut self) {
        match self.gesture {
            Some(Gesture::MoveSelection { .. }) => self.rewindow_all(),
            Some(Gesture::MoveGroup { moved: true, .. }) => self.rewindow_all(),
            Some(Gesture::Grab {
                what: Grabbed::Annotation { index, .. },
                moved: true,
                ..
            }) => self.rewindow(index),
            _ => {}
        }
    }

    /// Every comment takes the window under it, after a move of the
    /// selection or of a group. Taking every one covers the members a group
    /// lost during its move (Escape, H, a tool switch); a comment that did
    /// not move gets the window it already has.
    fn rewindow_all(&mut self) {
        for i in 0..self.annotations.len() {
            self.rewindow(i);
        }
    }

    /// Record the window under a moved marker, or under a moved area's
    /// center, as creating it there would.
    fn rewindow(&mut self, index: usize) {
        let Some(target) = self.annotations.get(index).map(|a| a.target) else {
            return;
        };
        let p = match target {
            Target::Marker(p) => p,
            Target::Area(r) => Point::new(r.x + r.w / 2, r.y + r.h / 2),
        };
        let window = self.window_at(p);
        if let Some(a) = self.annotations.get_mut(index) {
            a.window = window;
        }
    }

    /// Move the whole selection by the pointer's travel since the press,
    /// on its output, carrying everything placed in it along.
    fn move_selection(&mut self, start: Point, from: Rect, p: Point) {
        let Some(sel) = self.selection.as_mut() else {
            return;
        };
        let Some(out) = self.outputs.get(sel.output) else {
            return;
        };
        let bounds = out.bounds();
        // The selection at the press lies on the output, so each range holds
        // its position.
        let x = (from.x + p.x - start.x)
            .clamp(bounds.x.min(from.x), (bounds.right() - from.w).max(from.x));
        let y = (from.y + p.y - start.y)
            .clamp(bounds.y.min(from.y), (bounds.bottom() - from.h).max(from.y));
        let (dx, dy) = (x - sel.rect.x, y - sel.rect.y);
        if (dx, dy) == (0, 0) {
            return;
        }
        sel.rect = Rect::new(x, y, from.w, from.h);
        sel.window = None;
        for p in every_placed(self.annotations.len(), self.drawings.len()) {
            self.shift(p, dx, dy);
        }
    }

    /// Move what keep holds for as one piece by the pointer's travel since
    /// grab, keeping all of it inside the selection. offset is what earlier
    /// motions applied; the result is the new total. Everything placed lies
    /// inside the selection, so clamping each step to the room left gives the
    /// same total as clamping the whole travel to the room at the press.
    fn move_where(
        &mut self,
        keep: impl Fn(&Self, Placed) -> bool,
        grab: Point,
        offset: (i32, i32),
        p: Point,
    ) -> (i32, i32) {
        let (Some(sel), Some(e)) = (
            self.selection.as_ref().map(|s| s.rect),
            self.edges_where(|q| keep(self, q)),
        ) else {
            return offset;
        };
        let dx = (p.x - grab.x - offset.0)
            .clamp((sel.x - e.left).min(0), (sel.right() - e.right).max(0));
        let dy = (p.y - grab.y - offset.1)
            .clamp((sel.y - e.top).min(0), (sel.bottom() - e.bottom).max(0));
        if (dx, dy) != (0, 0) {
            for q in every_placed(self.annotations.len(), self.drawings.len()) {
                if keep(self, q) {
                    self.shift(q, dx, dy);
                }
            }
        }
        (offset.0 + dx, offset.1 + dy)
    }

    /// Move p by (dx, dy) as it is, with no limits.
    fn shift(&mut self, p: Placed, dx: i32, dy: i32) {
        match p {
            Placed::Annotation(i) => {
                if let Some(a) = self.annotations.get_mut(i) {
                    a.target = match a.target {
                        Target::Marker(m) => Target::Marker(m.offset(dx, dy)),
                        Target::Area(r) => Target::Area(Rect::new(r.x + dx, r.y + dy, r.w, r.h)),
                    };
                }
            }
            Placed::Drawing(i) => {
                if let Some(d) = self.drawings.get_mut(i) {
                    match &mut d.shape {
                        Shape::Arrow { from, to } | Shape::Line { from, to } => {
                            *from = from.offset(dx, dy);
                            *to = to.offset(dx, dy);
                        }
                        Shape::Text { at, .. } => *at = at.offset(dx, dy),
                    }
                }
            }
        }
    }

    fn drag_handle(&mut self, index: usize, end: End, p: Point, shift: bool) {
        let Some(d) = self.drawings.get(index) else {
            return;
        };
        let (from, to) = anchors(&d.shape);
        let fixed = if end == End::From { to } else { from };
        let p = if shift { self.snap(fixed, p) } else { p };
        let Some(d) = self.drawings.get_mut(index) else {
            return;
        };
        if let Shape::Arrow { from, to } | Shape::Line { from, to } = &mut d.shape {
            match end {
                End::From => *from = p,
                End::To => *to = p,
            }
        }
    }

    /// Move the grip's edges by the pointer's travel since the press. The
    /// selection stays on its output, keeps at least the click slop in each
    /// dimension (or its own size, when a window click made it smaller), and
    /// never shrinks past a comment or a drawing's anchor, so everything
    /// placed stays in the image and the report.
    fn resize(&mut self, grip: Grip, start: Point, from: Rect, p: Point) {
        let Some(sel) = self.selection.as_ref() else {
            return;
        };
        let Some(out) = self.outputs.get(sel.output) else {
            return;
        };
        let bounds = out.bounds();
        let slop = self.click_slop(sel.output);
        let (min_w, min_h) = (slop.min(from.w), slop.min(from.h));
        let placed = self.edges_where(|_| true);
        let (dx, dy) = (p.x - start.x, p.y - start.y);
        let (mut left, mut top) = (from.x, from.y);
        let (mut right, mut bottom) = (from.right(), from.bottom());
        // Each moving edge is clamped between the output's edge and the
        // nearer of the opposite edge less the minimum and what is placed.
        // Everything placed lies inside the selection and the minimum is at
        // most its size, so the inner limit never passes the output's edge.
        if grip.left() {
            let hi = placed.map_or(right - min_w, |e| e.left.min(right - min_w));
            left = (from.x + dx).clamp(bounds.x.min(hi), hi);
        }
        if grip.right() {
            let lo = placed.map_or(left + min_w, |e| e.right.max(left + min_w));
            right = (from.right() + dx).clamp(lo, bounds.right().max(lo));
        }
        if grip.top() {
            let hi = placed.map_or(bottom - min_h, |e| e.top.min(bottom - min_h));
            top = (from.y + dy).clamp(bounds.y.min(hi), hi);
        }
        if grip.bottom() {
            let lo = placed.map_or(top + min_h, |e| e.bottom.max(top + min_h));
            bottom = (from.bottom() + dy).clamp(lo, bounds.bottom().max(lo));
        }
        let rect = Rect::new(left, top, right - left, bottom - top);
        let Some(sel) = self.selection.as_mut() else {
            return;
        };
        if sel.rect != rect {
            sel.rect = rect;
            sel.window = None;
        }
    }

    /// The edges of p: a marker's point, an area's rect, or a drawing's
    /// anchors.
    fn edges_of(&self, p: Placed) -> Option<Edges> {
        match p {
            Placed::Annotation(i) => self.annotations.get(i).map(|a| match a.target {
                Target::Marker(p) => Edges::point(p),
                Target::Area(r) => Edges {
                    left: r.x,
                    top: r.y,
                    right: r.right(),
                    bottom: r.bottom(),
                },
            }),
            Placed::Drawing(i) => self.drawings.get(i).map(|d| {
                let (a, b) = anchors(&d.shape);
                Edges::point(a).union(Edges::point(b))
            }),
        }
    }

    /// The edges of everything placed that keep holds for; None when there
    /// is nothing.
    fn edges_where(&self, keep: impl Fn(Placed) -> bool) -> Option<Edges> {
        every_placed(self.annotations.len(), self.drawings.len())
            .filter(|&p| keep(p))
            .filter_map(|p| self.edges_of(p))
            .reduce(Edges::union)
    }

    /// Whether rect holds all of p's edges, so a rubber band over it picks
    /// it. A text is held by its top-left corner. Hidden comments are never
    /// picked.
    fn encloses(&self, rect: Rect, p: Placed) -> bool {
        if self.markers_hidden && matches!(p, Placed::Annotation(_)) {
            return false;
        }
        self.edges_of(p).is_some_and(|e| {
            e.left >= rect.x
                && e.top >= rect.y
                && e.right <= rect.right()
                && e.bottom <= rect.bottom()
        })
    }

    fn seq_of(&self, p: Placed) -> Option<u32> {
        match p {
            Placed::Annotation(i) => self.annotations.get(i).map(|a| a.seq),
            Placed::Drawing(i) => self.drawings.get(i).map(|d| d.seq),
        }
    }

    fn grouped(&self, p: Placed) -> bool {
        self.seq_of(p).is_some_and(|s| self.group.contains(&s))
    }
}

/// Whether a style change reaches drawing index: the selected or edited
/// drawing, or one in the group.
fn restyled(selected: Option<usize>, group: &[u32], index: usize, d: &Drawing) -> bool {
    selected == Some(index) || group.contains(&d.seq)
}

/// Every comment index, then every drawing index.
fn every_placed(annotations: usize, drawings: usize) -> impl Iterator<Item = Placed> {
    (0..annotations)
        .map(Placed::Annotation)
        .chain((0..drawings).map(Placed::Drawing))
}

/// A rect as its four edges, for bounds that may be a single point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edges {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Edges {
    fn point(p: Point) -> Self {
        Self {
            left: p.x,
            top: p.y,
            right: p.x,
            bottom: p.y,
        }
    }

    fn union(self, o: Self) -> Self {
        Self {
            left: self.left.min(o.left),
            top: self.top.min(o.top),
            right: self.right.max(o.right),
            bottom: self.bottom.max(o.bottom),
        }
    }
}

/// The points that place a shape: both ends of a stroke, or a text's corner
/// twice.
fn anchors(shape: &Shape) -> (Point, Point) {
    match shape {
        Shape::Arrow { from, to } | Shape::Line { from, to } => (*from, *to),
        Shape::Text { at, .. } => (*at, *at),
    }
}

#[cfg(test)]
mod tests {
    use crate::session::*;

    fn output(w: i32, h: i32, s: f64) -> Output {
        Output {
            logical: Rect::new(0, 0, (f64::from(w) / s) as i32, (f64::from(h) / s) as i32),
            width: w,
            height: h,
            s,
            windows: Vec::new(),
        }
    }

    fn window(n: u32, rect: Rect) -> PickWindow {
        PickWindow {
            rect,
            window: WindowRef {
                app_id: format!("app{n}"),
                title: Some(format!("Window {n}")),
            },
        }
    }

    /// The app id of an annotation's window.
    fn app_id(a: &Annotation) -> Option<&str> {
        a.window.as_ref().map(|w| w.app_id.as_str())
    }

    fn ev(x: f64, y: f64, hit: Hit) -> PointerEvent {
        PointerEvent {
            output: 0,
            x,
            y,
            hit,
            text_offset: None,
            shift: false,
        }
    }

    fn press(s: &mut Session, x: f64, y: f64, hit: Hit) -> Outcome {
        s.apply(Command::Press {
            ev: ev(x, y, hit),
            clicks: Clicks::Single,
        })
    }

    fn release(s: &mut Session, x: f64, y: f64, hit: Hit) -> Outcome {
        s.apply(Command::Release(ev(x, y, hit)))
    }

    /// Press, move through the midpoint and release, returning what the
    /// release asks for.
    fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64), hit: Hit) -> Outcome {
        press(s, from.0, from.1, hit);
        s.apply(Command::Motion(ev(
            (from.0 + to.0) / 2.0,
            (from.1 + to.1) / 2.0,
            hit,
        )));
        s.apply(Command::Motion(ev(to.0, to.1, hit)));
        release(s, to.0, to.1, hit)
    }

    fn click(s: &mut Session, x: f64, y: f64, hit: Hit) -> Outcome {
        press(s, x, y, hit);
        release(s, x, y, hit)
    }

    fn hold_ctrl(s: &mut Session) {
        s.apply(Command::Ctrl(true));
    }

    fn key(s: &mut Session, action: Action) -> Outcome {
        s.apply(Command::Key(action))
    }

    fn typed(s: &mut Session, text: &str) {
        key(s, Action::Field(FieldEdit::Insert(text.into())));
    }

    /// A session annotating the selection (100, 100, 400, 300) on one
    /// 1280x720 output.
    fn annotating() -> Session {
        let mut s = Session::new(vec![output(1280, 720, 1.0)]);
        assert_eq!(
            drag(&mut s, (100.0, 100.0), (500.0, 400.0), Hit::Nothing),
            Outcome::Continue,
            "a selection copies nothing"
        );
        assert_eq!(s.phase(), &Phase::Annotating);
        s
    }

    fn marker(s: &mut Session, x: f64, y: f64, comment: &str) {
        click(s, x, y, Hit::Selection);
        typed(s, comment);
        key(s, Action::Enter);
    }

    #[test]
    fn a_drag_selects_its_rect_and_starts_annotating() {
        let s = annotating();
        let sel = s.selection().expect("a selection");
        assert_eq!((sel.output, sel.rect), (0, Rect::new(100, 100, 400, 300)));
        assert_eq!(sel.window, None);
    }

    #[test]
    fn a_small_drag_is_a_click_and_a_click_on_nothing_selects_nothing() {
        let mut s = Session::new(vec![output(1280, 720, 1.0)]);
        assert_eq!(
            drag(&mut s, (100.0, 100.0), (103.0, 103.0), Hit::Nothing),
            Outcome::Continue
        );
        assert_eq!(s.phase(), &Phase::Selecting);
        assert!(s.selection().is_none());
        // Four pixels in one direction but not the other is still a click.
        drag(&mut s, (100.0, 100.0), (200.0, 102.0), Hit::Nothing);
        assert_eq!(s.phase(), &Phase::Selecting);
    }

    #[test]
    fn the_drag_threshold_scales_with_the_output() {
        let mut s = Session::new(vec![output(1280, 720, 2.0)]);
        drag(&mut s, (100.0, 100.0), (106.0, 106.0), Hit::Nothing);
        assert_eq!(s.phase(), &Phase::Selecting, "6 device px is 3 logical");
        drag(&mut s, (100.0, 100.0), (108.0, 108.0), Hit::Nothing);
        assert_eq!(s.phase(), &Phase::Annotating);
    }

    #[test]
    fn a_click_on_a_window_selects_it_clipped_to_the_output() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![
            window(7, Rect::new(1000, 600, 400, 300)),
            window(3, Rect::new(0, 0, 1280, 720)),
        ];
        let mut s = Session::new(vec![out]);
        s.apply(Command::Motion(ev(1100.0, 650.0, Hit::Nothing)));
        assert_eq!(s.hover_window(), None);
        click(&mut s, 1100.0, 650.0, Hit::Nothing);
        assert!(s.selection().is_none(), "without the windows key");
        hold_ctrl(&mut s);
        assert_eq!(
            s.hover_window().map(|(_, w)| w.window.app_id.as_str()),
            Some("app7")
        );
        assert_eq!(
            click(&mut s, 1100.0, 650.0, Hit::Nothing),
            Outcome::Continue,
            "a window click selects and copies nothing"
        );
        let sel = s.selection().expect("a selection");
        assert_eq!(sel.rect, Rect::new(1000, 600, 280, 120));
        assert_eq!(sel.window.as_ref().map(|w| w.app_id.as_str()), Some("app7"));
        assert_eq!(s.phase(), &Phase::Annotating);
    }

    #[test]
    fn a_selection_drag_is_clamped_to_its_output() {
        let mut s = Session::new(vec![output(1280, 720, 1.0)]);
        drag(&mut s, (1200.0, 100.0), (1500.0, 900.0), Hit::Nothing);
        let sel = s.selection().expect("a selection");
        assert_eq!(sel.rect, Rect::new(1200, 100, 80, 620));
    }

    #[test]
    fn a_drag_onto_another_output_stays_on_the_first() {
        let left = output(1280, 720, 1.0);
        let mut right = output(1280, 720, 1.0);
        right.logical = Rect::new(1280, 0, 1200, 600);
        let mut s = Session::new(vec![left, right]);
        press(&mut s, 1200.0, 100.0, Hit::Nothing);
        // The motion arrives on the right output's surface, at its local 120.
        let mut moved = ev(120.0, 300.0, Hit::Nothing);
        moved.output = 1;
        s.apply(Command::Motion(moved));
        s.apply(Command::Release(moved));
        let sel = s.selection().expect("a selection");
        assert_eq!((sel.output, sel.rect), (0, Rect::new(1200, 100, 80, 200)));
    }

    #[test]
    fn enter_selects_the_whole_output_under_the_pointer() {
        let left = output(1280, 720, 1.0);
        let mut right = output(2400, 1200, 2.0);
        right.logical = Rect::new(1280, 0, 1200, 600);
        let mut s = Session::new(vec![left, right]);
        assert_eq!(
            key(&mut s, Action::Enter),
            Outcome::Continue,
            "Enter while selecting selects and copies nothing"
        );
        assert_eq!(s.selection().map(|s| s.output), Some(0), "unknown pointer");
        key(&mut s, Action::Reselect);
        let mut on_right = ev(10.0, 10.0, Hit::Nothing);
        on_right.output = 1;
        s.apply(Command::Motion(on_right));
        key(&mut s, Action::Enter);
        let sel = s.selection().expect("a selection");
        assert_eq!((sel.output, sel.rect), (1, Rect::new(0, 0, 2400, 1200)));
    }

    #[test]
    fn escape_cancels_while_selecting_and_annotating() {
        let mut s = Session::new(vec![output(1280, 720, 1.0)]);
        assert_eq!(key(&mut s, Action::Escape), Outcome::Cancel);
        let mut s = annotating();
        assert_eq!(key(&mut s, Action::Escape), Outcome::Cancel);
    }

    #[test]
    fn enter_copies_the_report_and_ctrl_c_the_image_while_annotating() {
        let mut s = annotating();
        assert_eq!(key(&mut s, Action::Enter), Outcome::Done(Finish::Report));
        assert_eq!(key(&mut s, Action::Copy), Outcome::Done(Finish::Image));
    }

    #[test]
    fn dragging_a_grip_moves_its_edges() {
        let mut s = annotating();
        press(&mut s, 500.0, 250.0, Hit::Grip(Grip::Right));
        s.apply(Command::Motion(ev(600.0, 260.0, Hit::Nothing)));
        assert_eq!(s.resizing(), Some(Grip::Right));
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(100, 100, 500, 300))
        );
        release(&mut s, 600.0, 260.0, Hit::Nothing);
        assert_eq!(s.resizing(), None);
        assert_eq!(s.phase(), &Phase::Annotating);

        drag(
            &mut s,
            (100.0, 100.0),
            (50.0, 60.0),
            Hit::Grip(Grip::TopLeft),
        );
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(50, 60, 550, 340))
        );
        drag(
            &mut s,
            (300.0, 400.0),
            (300.0, 380.0),
            Hit::Grip(Grip::Bottom),
        );
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(50, 60, 550, 320))
        );
        assert!(s.annotations().is_empty() && s.drawings().is_empty());
    }

    #[test]
    fn a_resize_stays_on_the_output_and_keeps_a_minimum_size() {
        let mut s = annotating();
        drag(
            &mut s,
            (500.0, 250.0),
            (2000.0, 250.0),
            Hit::Grip(Grip::Right),
        );
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(100, 100, 1180, 300))
        );
        drag(
            &mut s,
            (100.0, 250.0),
            (1500.0, 250.0),
            Hit::Grip(Grip::Left),
        );
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(1276, 100, 4, 300)),
            "the left edge stops four pixels short of the right"
        );
        drag(
            &mut s,
            (1278.0, 100.0),
            (1278.0, -50.0),
            Hit::Grip(Grip::Top),
        );
        assert_eq!(s.selection().map(|s| s.rect.y), Some(0));
    }

    /// A window that is almost off the output gives a selection under the
    /// click slop, and every point of it is a grip.
    #[test]
    fn a_selection_under_the_slop_keeps_its_size_and_stays_on_its_output() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![window(7, Rect::new(-398, 200, 400, 300))];
        let mut s = Session::new(vec![out]);
        hold_ctrl(&mut s);
        click(&mut s, 1.0, 300.0, Hit::Nothing);
        let sliver = Rect::new(0, 200, 2, 300);
        assert_eq!(s.selection().map(|s| s.rect), Some(sliver));
        click(&mut s, 1.0, 300.0, Hit::Grip(Grip::Left));
        assert_eq!(s.selection().map(|s| s.rect), Some(sliver));
        assert!(
            s.selection().is_some_and(|s| s.window.is_some()),
            "a grip click without motion changes nothing"
        );
        drag(&mut s, (0.0, 300.0), (-50.0, 300.0), Hit::Grip(Grip::Left));
        assert_eq!(s.selection().map(|s| s.rect), Some(sliver), "past the edge");
        drag(&mut s, (0.0, 300.0), (10.0, 300.0), Hit::Grip(Grip::Left));
        assert_eq!(s.selection().map(|s| s.rect), Some(sliver), "inward");
        drag(&mut s, (2.0, 300.0), (100.0, 300.0), Hit::Grip(Grip::Right));
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(0, 200, 100, 300))
        );
    }

    #[test]
    fn a_resize_stops_at_comments_and_drawings() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        drag(&mut s, (300.0, 300.0), (400.0, 350.0), Hit::Selection);
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (420.0, 120.0), (480.0, 130.0), Hit::Selection);
        drag(
            &mut s,
            (100.0, 200.0),
            (300.0, 200.0),
            Hit::Grip(Grip::Left),
        );
        assert_eq!(s.selection().map(|s| s.rect.x), Some(150), "the marker");
        drag(
            &mut s,
            (300.0, 400.0),
            (300.0, 200.0),
            Hit::Grip(Grip::Bottom),
        );
        assert_eq!(
            s.selection().map(|s| s.rect.bottom()),
            Some(350),
            "the area's bottom"
        );
        drag(
            &mut s,
            (500.0, 200.0),
            (200.0, 200.0),
            Hit::Grip(Grip::Right),
        );
        assert_eq!(
            s.selection().map(|s| s.rect.right()),
            Some(480),
            "the line's far end"
        );
        drag(&mut s, (300.0, 100.0), (300.0, 300.0), Hit::Grip(Grip::Top));
        assert_eq!(
            s.selection().map(|s| s.rect.y),
            Some(120),
            "the line's near end"
        );
    }

    #[test]
    fn a_resize_forgets_the_window_the_selection_came_from() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![window(7, Rect::new(200, 200, 400, 300))];
        let mut s = Session::new(vec![out]);
        hold_ctrl(&mut s);
        click(&mut s, 300.0, 300.0, Hit::Nothing);
        click(&mut s, 600.0, 300.0, Hit::Grip(Grip::Right));
        assert!(
            s.selection().is_some_and(|s| s.window.is_some()),
            "a grip click without motion changes nothing"
        );
        drag(
            &mut s,
            (600.0, 300.0),
            (650.0, 300.0),
            Hit::Grip(Grip::Right),
        );
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(200, 200, 450, 300))
        );
        assert_eq!(s.selection().and_then(|s| s.window.as_ref()), None);
    }

    #[test]
    fn a_click_drops_a_marker_and_opens_a_new_popup() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![window(4, Rect::new(250, 200, 100, 100))];
        let mut s = Session::new(vec![out]);
        drag(&mut s, (100.0, 100.0), (500.0, 400.0), Hit::Nothing);
        click(&mut s, 300.0, 250.0, Hit::Selection);
        let Phase::Popup(p) = s.phase() else {
            panic!("expected the popup, got {:?}", s.phase());
        };
        assert_eq!((p.index, p.mode), (0, PopupMode::New));
        let a = &s.annotations()[0];
        assert_eq!(a.target, Target::Marker(Point::new(300, 250)));
        assert_eq!(app_id(a), Some("app4"));
        typed(&mut s, "Fix this");
        assert_eq!(key(&mut s, Action::Enter), Outcome::Continue, "Enter adds");
        assert_eq!(s.phase(), &Phase::Annotating);
        assert_eq!(s.annotations()[0].comment, "Fix this");
    }

    #[test]
    fn a_drag_inside_the_selection_makes_an_area_clamped_to_it() {
        let mut s = annotating();
        drag(&mut s, (150.0, 150.0), (900.0, 220.0), Hit::Selection);
        let a = &s.annotations()[0];
        assert_eq!(a.target, Target::Area(Rect::new(150, 150, 350, 70)));
        assert!(matches!(s.phase(), Phase::Popup(_)));
    }

    #[test]
    fn a_thin_area_drag_makes_nothing() {
        let mut s = annotating();
        drag(&mut s, (150.0, 150.0), (300.0, 152.0), Hit::Selection);
        assert!(s.annotations().is_empty());
        assert_eq!(s.phase(), &Phase::Annotating);
    }

    #[test]
    fn escape_in_a_new_popup_removes_the_annotation() {
        let mut s = annotating();
        click(&mut s, 300.0, 250.0, Hit::Selection);
        typed(&mut s, "draft");
        key(&mut s, Action::Escape);
        assert!(s.annotations().is_empty());
        assert_eq!(s.phase(), &Phase::Annotating);
    }

    #[test]
    fn escape_in_an_edit_popup_restores_the_comment() {
        let mut s = annotating();
        marker(&mut s, 300.0, 250.0, "first");
        click(&mut s, 300.0, 250.0, Hit::Annotation(0));
        let Phase::Popup(p) = s.phase() else {
            panic!("expected the popup");
        };
        assert_eq!(p.mode, PopupMode::Edit);
        assert_eq!(p.field.text(), "first");
        key(&mut s, Action::Field(FieldEdit::SelectAll));
        typed(&mut s, "second");
        key(&mut s, Action::Escape);
        assert_eq!(s.annotations()[0].comment, "first");
        click(&mut s, 300.0, 250.0, Hit::Annotation(0));
        key(&mut s, Action::Field(FieldEdit::SelectAll));
        typed(&mut s, "second");
        click(&mut s, 0.0, 0.0, Hit::PopupButton(PopupButton::Confirm));
        assert_eq!(s.annotations()[0].comment, "second");
    }

    #[test]
    fn the_popup_is_modal_and_done_is_refused_while_it_is_open() {
        let mut s = annotating();
        click(&mut s, 300.0, 250.0, Hit::Selection);
        assert_eq!(key(&mut s, Action::Copy), Outcome::Continue);
        click(&mut s, 200.0, 200.0, Hit::Selection);
        click(&mut s, 200.0, 200.0, Hit::Toolbar(Button::Copy));
        assert_eq!(s.annotations().len(), 1, "presses outside are ignored");
        assert!(matches!(s.phase(), Phase::Popup(_)));
        assert_eq!(key(&mut s, Action::Enter), Outcome::Continue);
        assert_eq!(key(&mut s, Action::Enter), Outcome::Done(Finish::Report));
    }

    #[test]
    fn deleting_and_undo_renumber_by_position() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        marker(&mut s, 200.0, 200.0, "two");
        marker(&mut s, 250.0, 250.0, "three");
        click(&mut s, 150.0, 150.0, Hit::Annotation(0));
        click(&mut s, 0.0, 0.0, Hit::PopupButton(PopupButton::Delete));
        let comments: Vec<_> = s.annotations().iter().map(|a| a.comment.as_str()).collect();
        assert_eq!(comments, ["two", "three"]);
        key(&mut s, Action::Undo);
        let comments: Vec<_> = s.annotations().iter().map(|a| a.comment.as_str()).collect();
        assert_eq!(comments, ["two"]);
    }

    #[test]
    fn reselect_clears_everything_and_goes_back_to_selecting() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (150.0, 150.0), (250.0, 250.0), Hit::Selection);
        key(&mut s, Action::Reselect);
        assert_eq!(s.phase(), &Phase::Selecting);
        assert!(s.selection().is_none());
        assert!(s.annotations().is_empty() && s.drawings().is_empty());
        assert_eq!(s.tool(), Tool::Arrow, "the tool is kept");
    }

    #[test]
    fn h_toggles_marker_visibility() {
        let mut s = annotating();
        assert!(!s.markers_hidden());
        key(&mut s, Action::ToggleMarkers);
        assert!(s.markers_hidden());
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Eye));
        assert!(!s.markers_hidden());
    }

    #[test]
    fn delete_clears_all_when_nothing_is_selected() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        key(&mut s, Action::Backspace);
        assert_eq!(s.annotations().len(), 1, "Backspace needs a selection");
        key(&mut s, Action::Delete);
        assert!(s.annotations().is_empty());
    }

    #[test]
    fn a_toolbar_button_acts_only_when_released_over_it() {
        let mut s = annotating();
        press(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Cancel));
        assert_eq!(
            release(&mut s, 0.0, 0.0, Hit::Selection),
            Outcome::Continue,
            "released elsewhere"
        );
        assert_eq!(
            click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Cancel)),
            Outcome::Cancel
        );
        assert_eq!(
            click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Copy)),
            Outcome::Done(Finish::Report)
        );
        assert_eq!(
            click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Image)),
            Outcome::Done(Finish::Image)
        );
    }

    #[test]
    fn an_arrow_drag_makes_a_selected_arrow_with_the_current_style() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Arrow));
        key(&mut s, Action::Swatch(Swatch::Blue));
        drag(&mut s, (150.0, 300.0), (350.0, 150.0), Hit::Selection);
        let d = &s.drawings()[0];
        assert_eq!(
            d.shape,
            Shape::Arrow {
                from: Point::new(150, 300),
                to: Point::new(350, 150)
            }
        );
        assert_eq!(d.style.color, Swatch::Blue);
        assert_eq!(s.selected(), Some(0));
        assert_eq!(s.phase(), &Phase::Annotating, "drawings have no popup");
    }

    #[test]
    fn a_short_stroke_makes_nothing() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (150.0, 150.0), (152.0, 153.0), Hit::Selection);
        assert!(s.drawings().is_empty());
    }

    #[test]
    fn a_stroke_is_clamped_to_the_selection() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (150.0, 150.0), (900.0, 20.0), Hit::Selection);
        assert_eq!(
            s.drawings()[0].shape,
            Shape::Line {
                from: Point::new(150, 150),
                to: Point::new(500, 100)
            }
        );
    }

    #[test]
    fn shift_snaps_a_stroke_to_45_degrees() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        press(&mut s, 200.0, 200.0, Hit::Selection);
        let mut m = ev(300.0, 210.0, Hit::Selection);
        m.shift = true;
        s.apply(Command::Motion(m));
        s.apply(Command::Release(m));
        let Shape::Line { from, to } = s.drawings()[0].shape.clone() else {
            panic!("a line");
        };
        assert_eq!(from, Point::new(200, 200));
        assert_eq!(to.y, 200, "snapped horizontal");
        assert!((to.x - 300).abs() <= 1);
        // A diagonal snap that would leave the selection is shortened along
        // the diagonal.
        press(&mut s, 450.0, 350.0, Hit::Selection);
        let mut m = ev(700.0, 640.0, Hit::Selection);
        m.shift = true;
        s.apply(Command::Motion(m));
        s.apply(Command::Release(m));
        let Shape::Line { from, to } = s.drawings()[1].shape.clone() else {
            panic!("a line");
        };
        assert_eq!(to.x - from.x, to.y - from.y, "still 45 degrees");
        assert!(to.x <= 500 && to.y <= 400);
    }

    #[test]
    fn style_changes_restyle_the_selected_drawing_only() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (150.0, 150.0), (250.0, 150.0), Hit::Selection);
        drag(&mut s, (150.0, 250.0), (250.0, 250.0), Hit::Selection);
        assert_eq!(s.selected(), Some(1));
        key(&mut s, Action::Swatch(Swatch::Green));
        key(&mut s, Action::SizeStep { up: true });
        key(&mut s, Action::ToggleOutline);
        let d = &s.drawings()[1];
        assert_eq!(
            d.style,
            Style {
                color: Swatch::Green,
                size: Size::Large,
                outline: false
            }
        );
        assert_eq!(s.drawings()[0].style, Style::default());
        // With nothing selected only the current style changes.
        click(&mut s, 400.0, 350.0, Hit::Nothing);
        assert_eq!(s.selected(), None);
        key(&mut s, Action::Swatch(Swatch::Purple));
        assert_eq!(s.drawings()[1].style.color, Swatch::Green);
        assert_eq!(s.style().color, Swatch::Purple);
    }

    #[test]
    fn the_palette_popover_picks_a_color_and_closes() {
        let mut s = annotating();
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Color));
        assert_eq!(s.popover(), Some(PopoverKind::Color));
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Size));
        assert_eq!(s.popover(), Some(PopoverKind::Size), "one at a time");
        click(&mut s, 0.0, 0.0, Hit::Choice(Choice::Size(Size::Huge)));
        assert_eq!((s.popover(), s.style().size), (None, Size::Huge));
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Color));
        click(
            &mut s,
            0.0,
            0.0,
            Hit::Choice(Choice::Swatch(Swatch::Yellow)),
        );
        assert_eq!((s.popover(), s.style().color), (None, Swatch::Yellow));
    }

    #[test]
    fn a_press_outside_an_open_popover_only_closes_it() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Color));
        drag(&mut s, (150.0, 150.0), (250.0, 250.0), Hit::Selection);
        assert_eq!(s.popover(), None);
        assert!(s.drawings().is_empty(), "the press was consumed");
    }

    #[test]
    fn escape_closes_the_popover_before_it_cancels() {
        let mut s = annotating();
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Color));
        assert_eq!(key(&mut s, Action::Escape), Outcome::Continue);
        assert_eq!(s.popover(), None);
        assert_eq!(key(&mut s, Action::Escape), Outcome::Cancel);
    }

    #[test]
    fn dragging_a_drawing_moves_it_and_keeps_it_inside_the_selection() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (200.0, 200.0), (300.0, 250.0), Hit::Selection);
        click(&mut s, 400.0, 380.0, Hit::Selection);
        assert_eq!(s.selected(), None, "a press on empty space deselects");
        drag(&mut s, (250.0, 225.0), (270.0, 235.0), Hit::Drawing(0));
        assert_eq!(s.selected(), Some(0));
        assert_eq!(
            s.drawings()[0].shape,
            Shape::Arrow {
                from: Point::new(220, 210),
                to: Point::new(320, 260)
            }
        );
        drag(&mut s, (270.0, 235.0), (900.0, 900.0), Hit::Drawing(0));
        assert_eq!(
            s.drawings()[0].shape,
            Shape::Arrow {
                from: Point::new(400, 350),
                to: Point::new(500, 400)
            },
            "stopped at the selection's corner"
        );
        assert_eq!(s.drawings().len(), 1, "moving draws nothing new");
    }

    #[test]
    fn a_handle_moves_one_end() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (200.0, 200.0), (300.0, 200.0), Hit::Selection);
        drag(
            &mut s,
            (300.0, 200.0),
            (350.0, 260.0),
            Hit::Handle(0, End::To),
        );
        assert_eq!(
            s.drawings()[0].shape,
            Shape::Line {
                from: Point::new(200, 200),
                to: Point::new(350, 260)
            }
        );
    }

    #[test]
    fn backspace_and_delete_remove_the_selected_drawing() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "keep");
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (200.0, 200.0), (300.0, 200.0), Hit::Selection);
        drag(&mut s, (200.0, 300.0), (300.0, 300.0), Hit::Selection);
        key(&mut s, Action::Backspace);
        assert_eq!(s.drawings().len(), 1);
        assert_eq!(s.selected(), None);
        click(&mut s, 250.0, 200.0, Hit::Drawing(0));
        key(&mut s, Action::Delete);
        assert!(s.drawings().is_empty());
        assert_eq!(s.annotations().len(), 1, "the marker stays");
    }

    #[test]
    fn undo_removes_the_newest_annotation_or_drawing() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        key(&mut s, Action::Tool(Tool::Line));
        drag(&mut s, (200.0, 200.0), (300.0, 200.0), Hit::Selection);
        key(&mut s, Action::Tool(Tool::Comment));
        marker(&mut s, 160.0, 160.0, "two");
        key(&mut s, Action::Undo);
        assert_eq!((s.annotations().len(), s.drawings().len()), (1, 1));
        key(&mut s, Action::Undo);
        assert_eq!((s.annotations().len(), s.drawings().len()), (1, 0));
        assert_eq!(s.selected(), None);
        key(&mut s, Action::Undo);
        assert!(s.annotations().is_empty());
    }

    #[test]
    fn the_text_tool_types_in_place_and_enter_commits() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        assert_eq!(s.phase().name(), "text");
        assert_eq!(s.key_mode(), KeyMode::Field);
        typed(&mut s, "Too big");
        assert_eq!(s.drawings()[0].text(), "Too big", "the drawing follows");
        key(&mut s, Action::Enter);
        assert_eq!(s.phase(), &Phase::Annotating);
        assert_eq!(
            s.drawings()[0].shape,
            Shape::Text {
                at: Point::new(200, 150),
                text: "Too big".into()
            }
        );
        assert_eq!(s.selected(), Some(0));
    }

    #[test]
    fn an_empty_or_canceled_new_text_is_removed() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        key(&mut s, Action::Enter);
        assert!(s.drawings().is_empty());
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "gone");
        key(&mut s, Action::Escape);
        assert!(s.drawings().is_empty());
        assert_eq!(s.phase(), &Phase::Annotating);
    }

    #[test]
    fn a_press_outside_the_text_commits_it_and_is_consumed() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "label");
        click(&mut s, 400.0, 300.0, Hit::Selection);
        assert_eq!(s.phase(), &Phase::Annotating);
        assert_eq!(s.drawings().len(), 1, "no second text was started");
        assert_eq!(s.drawings()[0].text(), "label");
    }

    #[test]
    fn editing_a_text_again_and_canceling_restores_it() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "first");
        key(&mut s, Action::Enter);
        let mut p = ev(210.0, 160.0, Hit::Drawing(0));
        p.text_offset = Some(2);
        s.apply(Command::Press {
            ev: p,
            clicks: Clicks::Single,
        });
        s.apply(Command::Release(p));
        let Phase::Text(edit) = s.phase() else {
            panic!("editing");
        };
        assert_eq!(edit.field.caret(), 2, "the caret lands at the click");
        typed(&mut s, "XX");
        assert_eq!(s.drawings()[0].text(), "fiXXrst");
        key(&mut s, Action::Escape);
        assert_eq!(s.drawings()[0].text(), "first");
    }

    /// With Ctrl held, a drag anywhere inside the selection moves it on its
    /// output, and everything placed in it moves along. The comments take
    /// the windows under their new places.
    #[test]
    fn ctrl_and_a_drag_move_the_selection_with_what_is_placed() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![
            window(4, Rect::new(0, 0, 640, 720)),
            window(5, Rect::new(640, 0, 640, 720)),
        ];
        let mut s = Session::new(vec![out]);
        drag(&mut s, (100.0, 100.0), (500.0, 400.0), Hit::Nothing);
        marker(&mut s, 200.0, 200.0, "one");
        drag(&mut s, (300.0, 300.0), (400.0, 350.0), Hit::Selection);
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (150.0, 150.0), (250.0, 160.0), Hit::Selection);
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 250.0, Hit::Selection);
        typed(&mut s, "hi");
        key(&mut s, Action::Enter);
        fn windows(s: &Session) -> Vec<Option<&str>> {
            s.annotations().iter().map(app_id).collect()
        }
        assert_eq!(windows(&s), [Some("app4"), Some("app4")]);

        hold_ctrl(&mut s);
        press(&mut s, 300.0, 250.0, Hit::Selection);
        s.apply(Command::Motion(ev(900.0, 300.0, Hit::Selection)));
        assert!(s.moving_selection());
        release(&mut s, 900.0, 300.0, Hit::Selection);
        assert!(!s.moving_selection());
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(700, 150, 400, 300))
        );
        let targets: Vec<Target> = s.annotations().iter().map(|a| a.target).collect();
        assert_eq!(
            targets,
            [
                Target::Marker(Point::new(800, 250)),
                Target::Area(Rect::new(900, 350, 100, 50)),
            ],
            "the comments moved along, and the drag made no area"
        );
        assert_eq!(windows(&s), [Some("app5"), Some("app5")]);
        let shapes: Vec<&Shape> = s.drawings().iter().map(|d| &d.shape).collect();
        assert_eq!(
            shapes,
            [
                &Shape::Arrow {
                    from: Point::new(750, 200),
                    to: Point::new(850, 210)
                },
                &Shape::Text {
                    at: Point::new(800, 300),
                    text: "hi".into()
                },
            ]
        );

        drag(&mut s, (800.0, 250.0), (2000.0, -500.0), Hit::Selection);
        assert_eq!(
            s.selection().map(|s| s.rect),
            Some(Rect::new(880, 0, 400, 300)),
            "on the output"
        );
        assert_eq!(
            s.annotations().first().map(|a| a.target),
            Some(Target::Marker(Point::new(980, 100)))
        );
    }

    #[test]
    fn a_move_forgets_the_window_the_selection_came_from() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![window(7, Rect::new(200, 200, 400, 300))];
        let mut s = Session::new(vec![out]);
        hold_ctrl(&mut s);
        click(&mut s, 300.0, 300.0, Hit::Nothing);
        // Ctrl, still held, now moves the selection.
        click(&mut s, 300.0, 300.0, Hit::Selection);
        assert!(
            s.selection().is_some_and(|s| s.window.is_some()),
            "a click without motion moves nothing"
        );
        drag(&mut s, (300.0, 300.0), (310.0, 300.0), Hit::Selection);
        assert_eq!(s.selection().and_then(|s| s.window.as_ref()), None);
    }

    /// A press on a marker or an area's badge opens its comment on a
    /// release within the click slop, and moves it once the pointer goes
    /// further, inside the selection. A moved comment takes the window
    /// under its new place.
    #[test]
    fn a_drag_moves_a_marker_or_an_area_and_a_click_opens_it() {
        let mut out = output(1280, 720, 1.0);
        out.windows = vec![
            window(4, Rect::new(0, 0, 640, 720)),
            window(5, Rect::new(640, 0, 640, 720)),
        ];
        let mut s = Session::new(vec![out]);
        drag(&mut s, (100.0, 100.0), (900.0, 500.0), Hit::Nothing);
        marker(&mut s, 200.0, 200.0, "one");
        drag(&mut s, (300.0, 300.0), (400.0, 350.0), Hit::Selection);
        key(&mut s, Action::Enter);
        let target = |s: &Session, i: usize| s.annotations().get(i).map(|a| a.target);
        fn app_of(s: &Session, i: usize) -> Option<&str> {
            s.annotations().get(i).and_then(app_id)
        }
        assert_eq!(app_of(&s, 0), Some("app4"));

        press(&mut s, 200.0, 200.0, Hit::Annotation(0));
        s.apply(Command::Motion(ev(202.0, 201.0, Hit::Annotation(0))));
        release(&mut s, 202.0, 201.0, Hit::Annotation(0));
        let Phase::Popup(p) = s.phase() else {
            panic!("a click opens the marker, got {:?}", s.phase());
        };
        assert_eq!((p.index, p.mode), (0, PopupMode::Edit));
        key(&mut s, Action::Escape);
        assert_eq!(target(&s, 0), Some(Target::Marker(Point::new(200, 200))));

        drag(&mut s, (200.0, 200.0), (700.0, 250.0), Hit::Annotation(0));
        assert_eq!(s.phase(), &Phase::Annotating, "a drag opens nothing");
        assert_eq!(target(&s, 0), Some(Target::Marker(Point::new(700, 250))));
        assert_eq!(app_of(&s, 0), Some("app5"));
        drag(&mut s, (700.0, 250.0), (2000.0, 2000.0), Hit::Annotation(0));
        assert_eq!(target(&s, 0), Some(Target::Marker(Point::new(900, 500))));

        drag(&mut s, (300.0, 300.0), (50.0, 50.0), Hit::Annotation(1));
        assert_eq!(
            target(&s, 1),
            Some(Target::Area(Rect::new(100, 100, 100, 50))),
            "kept inside the selection"
        );
        drag(&mut s, (100.0, 100.0), (2000.0, 2000.0), Hit::Annotation(1));
        assert_eq!(
            target(&s, 1),
            Some(Target::Area(Rect::new(800, 450, 100, 50)))
        );
        assert_eq!(app_of(&s, 1), Some("app5"));
    }

    /// In the Text tool a click on a text edits it and a drag moves it.
    #[test]
    fn in_the_text_tool_a_click_edits_a_text_and_a_drag_moves_it() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "hi");
        key(&mut s, Action::Enter);
        let at = |s: &Session| match s.drawings().first().map(|d| &d.shape) {
            Some(Shape::Text { at, .. }) => Some(*at),
            _ => None,
        };

        click(&mut s, 205.0, 155.0, Hit::Drawing(0));
        assert_eq!(s.phase().name(), "text", "a click edits");
        key(&mut s, Action::Escape);
        assert_eq!(s.phase(), &Phase::Annotating);

        drag(&mut s, (205.0, 155.0), (305.0, 255.0), Hit::Drawing(0));
        assert_eq!(s.phase(), &Phase::Annotating, "a drag edits nothing");
        assert_eq!(at(&s), Some(Point::new(300, 250)));
        assert_eq!(s.selected(), Some(0));
    }

    /// A press on a text's edge moves it with any tool, selecting it; while
    /// the text is being edited, its edge moves it and typing goes on.
    #[test]
    fn a_text_edge_moves_the_text_and_editing_goes_on() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "hi");
        let at = |s: &Session| match s.drawings().first().map(|d| &d.shape) {
            Some(Shape::Text { at, .. }) => Some(*at),
            _ => None,
        };

        drag(&mut s, (195.0, 145.0), (295.0, 195.0), Hit::TextEdge(0));
        assert_eq!(s.phase().name(), "text", "still typing");
        assert_eq!(at(&s), Some(Point::new(300, 200)));
        typed(&mut s, "!");
        key(&mut s, Action::Enter);
        assert_eq!(s.drawings().first().map(Drawing::text), Some("hi!"));
        assert_eq!(s.selected(), Some(0));

        click(&mut s, 450.0, 380.0, Hit::Selection);
        assert_eq!(s.phase().name(), "text", "a new text");
        key(&mut s, Action::Escape);
        assert_eq!(s.selected(), None);
        drag(&mut s, (295.0, 195.0), (245.0, 175.0), Hit::TextEdge(0));
        assert_eq!(s.phase(), &Phase::Annotating, "the Text tool edits nothing");
        assert_eq!(at(&s), Some(Point::new(250, 180)));
        assert_eq!(s.selected(), Some(0));
    }

    /// A key that removes something during a press ends the press, so the
    /// press acts on nothing that took the removed one's place.
    #[test]
    fn a_removal_during_a_press_ends_it() {
        let shape = |s: &Session, i: usize| s.drawings().get(i).map(|d| d.shape.clone());
        for released_at in [(205.0, 205.0), (300.0, 300.0)] {
            let mut s = annotating();
            key(&mut s, Action::Tool(Tool::Arrow));
            drag(&mut s, (150.0, 150.0), (180.0, 160.0), Hit::Selection);
            key(&mut s, Action::Tool(Tool::Text));
            click(&mut s, 200.0, 200.0, Hit::Selection);
            typed(&mut s, "hi");
            key(&mut s, Action::Enter);
            key(&mut s, Action::Tool(Tool::Arrow));
            drag(&mut s, (150.0, 350.0), (250.0, 360.0), Hit::Selection);
            let last = shape(&s, 2);
            key(&mut s, Action::Tool(Tool::Text));
            click(&mut s, 160.0, 152.0, Hit::Drawing(0));
            assert_eq!(s.selected(), Some(0));

            press(&mut s, 205.0, 205.0, Hit::Drawing(1));
            key(&mut s, Action::Backspace);
            s.apply(Command::Motion(ev(
                released_at.0,
                released_at.1,
                Hit::Selection,
            )));
            release(&mut s, released_at.0, released_at.1, Hit::Selection);
            assert_eq!(s.phase(), &Phase::Annotating, "nothing is edited");
            key(&mut s, Action::Enter);
            assert_eq!(s.drawings().len(), 2);
            assert_eq!(shape(&s, 1), last, "the last arrow is untouched");
        }
    }

    /// Enter on an emptied text while its edge is being dragged removes the
    /// text and ends the drag, so the drawing that takes its index stays.
    /// Escape after a move of a text being edited restores its words and
    /// keeps the move.
    #[test]
    fn a_text_removed_during_its_edge_move_ends_the_move() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "hi");
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (300.0, 300.0), (400.0, 350.0), Hit::Selection);
        let arrow = s.drawings().get(1).map(|d| d.shape.clone());
        key(&mut s, Action::Tool(Tool::Text));

        click(&mut s, 205.0, 155.0, Hit::Drawing(0));
        assert_eq!(s.phase().name(), "text");
        drag(&mut s, (195.0, 150.0), (215.0, 170.0), Hit::TextEdge(0));
        key(&mut s, Action::Escape);
        assert_eq!(s.drawings().first().map(Drawing::text), Some("hi"));
        assert_eq!(
            s.drawings().first().map(|d| anchors(&d.shape).0),
            Some(Point::new(220, 170)),
            "the move stays"
        );

        click(&mut s, 225.0, 175.0, Hit::Drawing(0));
        key(&mut s, Action::Field(FieldEdit::SelectAll));
        key(&mut s, Action::Field(FieldEdit::Backspace));
        press(&mut s, 215.0, 170.0, Hit::TextEdge(0));
        key(&mut s, Action::Enter);
        s.apply(Command::Motion(ev(250.0, 200.0, Hit::Selection)));
        release(&mut s, 250.0, 200.0, Hit::Selection);
        assert_eq!(s.drawings().len(), 1, "the empty text is gone");
        assert_eq!(s.drawings().first().map(|d| d.shape.clone()), arrow);
    }

    /// The comments take the windows under their new places when a move of
    /// the selection ends, also when a key removes one during the move or
    /// finishes the screenshot.
    #[test]
    fn a_moved_selection_rewindows_its_comments_however_the_move_ends() {
        let start = || {
            let mut out = output(1280, 720, 1.0);
            out.windows = vec![
                window(4, Rect::new(0, 0, 640, 720)),
                window(5, Rect::new(640, 0, 640, 720)),
            ];
            let mut s = Session::new(vec![out]);
            drag(&mut s, (100.0, 100.0), (500.0, 400.0), Hit::Nothing);
            marker(&mut s, 200.0, 200.0, "one");
            marker(&mut s, 300.0, 300.0, "two");
            hold_ctrl(&mut s);
            press(&mut s, 300.0, 250.0, Hit::Selection);
            s.apply(Command::Motion(ev(900.0, 250.0, Hit::Selection)));
            s
        };
        fn windows(s: &Session) -> Vec<Option<&str>> {
            s.annotations().iter().map(app_id).collect()
        }

        let mut s = start();
        key(&mut s, Action::Undo);
        release(&mut s, 900.0, 250.0, Hit::Selection);
        assert_eq!(windows(&s), [Some("app5")], "after Ctrl+Z");

        let mut s = start();
        assert_eq!(
            s.apply(Command::Key(Action::Enter)),
            Outcome::Done(Finish::Report)
        );
        assert_eq!(windows(&s), [Some("app5"), Some("app5")], "at a finish");
    }

    /// The delete button on a text removes it on a release over it, and
    /// only that text.
    #[test]
    fn the_delete_button_removes_its_text() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        for (x, y, text) in [(200.0, 150.0, "one"), (200.0, 300.0, "two")] {
            click(&mut s, x, y, Hit::Selection);
            typed(&mut s, text);
            key(&mut s, Action::Enter);
        }
        press(&mut s, 250.0, 140.0, Hit::DeleteText(0));
        release(&mut s, 400.0, 140.0, Hit::Nothing);
        assert_eq!(s.drawings().len(), 2, "released off the button");
        click(&mut s, 250.0, 140.0, Hit::DeleteText(0));
        let texts: Vec<&str> = s.drawings().iter().map(Drawing::text).collect();
        assert_eq!(texts, ["two"]);
    }

    #[test]
    fn a_double_click_edits_a_text_with_any_tool() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "one two");
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Arrow));
        let mut p = ev(210.0, 160.0, Hit::Drawing(0));
        p.text_offset = Some(5);
        click(&mut s, 210.0, 160.0, Hit::Drawing(0));
        assert_eq!(s.phase(), &Phase::Annotating, "a single click selects");
        s.apply(Command::Press {
            ev: p,
            clicks: Clicks::Double,
        });
        s.apply(Command::Release(p));
        let Some(field) = s.field() else {
            panic!("editing");
        };
        assert_eq!(field.selection(), Some((4, 7)), "the word is selected");
    }

    #[test]
    fn a_triple_click_selects_the_whole_text_and_more_presses_keep_it() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "one two three");
        let mut p = ev(210.0, 160.0, Hit::TextBox);
        p.text_offset = Some(5);
        let mut selected = Vec::new();
        for clicks in [
            Clicks::Single,
            Clicks::Double,
            Clicks::Triple,
            Clicks::Triple,
        ] {
            s.apply(Command::Press { ev: p, clicks });
            s.apply(Command::Release(p));
            selected.push(s.field().and_then(|f| f.selection()));
        }
        assert_eq!(
            selected,
            [None, Some((4, 7)), Some((0, 13)), Some((0, 13))],
            "the caret, the word, then all of the text"
        );
        typed(&mut s, "x");
        assert_eq!(s.drawings()[0].text(), "x", "typing replaces all of it");
    }

    #[test]
    fn a_triple_click_on_a_committed_text_edits_it_with_all_selected() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "one two");
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Arrow));
        let mut p = ev(210.0, 160.0, Hit::Drawing(0));
        p.text_offset = Some(5);
        s.apply(Command::Press {
            ev: p,
            clicks: Clicks::Triple,
        });
        s.apply(Command::Release(p));
        let Some(field) = s.field() else {
            panic!("editing");
        };
        assert_eq!(field.selection(), Some((0, 7)), "all of it is selected");
    }

    #[test]
    fn a_style_change_while_typing_restyles_the_text() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "hi");
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Color));
        click(&mut s, 0.0, 0.0, Hit::Choice(Choice::Swatch(Swatch::White)));
        assert_eq!(s.phase().name(), "text", "still typing");
        assert_eq!(s.drawings()[0].style.color, Swatch::White);
    }

    #[test]
    fn the_copy_button_while_typing_commits_the_text_and_finishes() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 200.0, 150.0, Hit::Selection);
        typed(&mut s, "done");
        assert_eq!(
            click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Copy)),
            Outcome::Done(Finish::Report)
        );
        assert_eq!(s.drawings()[0].text(), "done");
    }

    #[test]
    fn paste_asks_the_app_and_inserts_what_comes_back() {
        let mut s = annotating();
        click(&mut s, 300.0, 250.0, Hit::Selection);
        assert_eq!(key(&mut s, Action::Field(FieldEdit::Paste)), Outcome::Paste);
        s.apply(Command::Pasted("pasted\nwords".into()));
        assert_eq!(s.field().map(TextField::text), Some("pasted words"));
    }

    #[test]
    fn a_hidden_marker_is_still_numbered_and_exported() {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        key(&mut s, Action::ToggleMarkers);
        assert_eq!(s.annotations().len(), 1);
    }

    /// A press with Shift held.
    fn shift_ev(x: f64, y: f64, hit: Hit) -> PointerEvent {
        PointerEvent {
            shift: true,
            ..ev(x, y, hit)
        }
    }

    fn shift_click(s: &mut Session, x: f64, y: f64, hit: Hit) {
        s.apply(Command::Press {
            ev: shift_ev(x, y, hit),
            clicks: Clicks::Single,
        });
        s.apply(Command::Release(shift_ev(x, y, hit)));
    }

    /// Annotating (100, 100, 400, 300) with, in creation order: marker 1 at
    /// (150, 150); area 2 at (200, 200, 60, 40); an arrow from (300, 150) to
    /// (350, 180); the text "hi" at (320, 300); marker 3 at (450, 350). The
    /// Select tool is on.
    fn placed() -> Session {
        let mut s = annotating();
        marker(&mut s, 150.0, 150.0, "one");
        drag(&mut s, (200.0, 200.0), (260.0, 240.0), Hit::Selection);
        typed(&mut s, "two");
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (300.0, 150.0), (350.0, 180.0), Hit::Selection);
        key(&mut s, Action::Tool(Tool::Text));
        click(&mut s, 320.0, 300.0, Hit::Selection);
        typed(&mut s, "hi");
        key(&mut s, Action::Enter);
        key(&mut s, Action::Tool(Tool::Comment));
        marker(&mut s, 450.0, 350.0, "three");
        key(&mut s, Action::Tool(Tool::Select));
        assert_eq!((s.annotations().len(), s.drawings().len()), (3, 2));
        assert_eq!(s.group_len(), 0);
        s
    }

    fn members(s: &Session) -> Vec<Placed> {
        every_placed(s.annotations().len(), s.drawings().len())
            .filter(|&p| s.in_group(p))
            .collect()
    }

    const ENCLOSED: [Placed; 4] = [
        Placed::Annotation(0),
        Placed::Annotation(1),
        Placed::Drawing(0),
        Placed::Drawing(1),
    ];

    #[test]
    fn a_rubber_band_picks_what_it_encloses_whole() {
        let mut s = placed();
        press(&mut s, 140.0, 140.0, Hit::Selection);
        s.apply(Command::Motion(ev(380.0, 320.0, Hit::Selection)));
        assert_eq!(
            s.provisional(),
            Some(Provisional::Marquee(Rect::new(140, 140, 240, 180)))
        );
        assert_eq!(members(&s), ENCLOSED, "picked while dragged");
        assert_eq!(s.group_len(), 0, "the group changes at the release");
        release(&mut s, 380.0, 320.0, Hit::Selection);
        assert_eq!(members(&s), ENCLOSED);
        assert_eq!(s.provisional(), None);

        // Over only part of the area and none of the rest, it picks nothing,
        // and the group it replaces is gone.
        drag(&mut s, (190.0, 190.0), (230.0, 230.0), Hit::Selection);
        assert_eq!(members(&s), []);

        drag(&mut s, (140.0, 140.0), (170.0, 170.0), Hit::Selection);
        assert_eq!(members(&s), [Placed::Annotation(0)]);
        s.apply(Command::Press {
            ev: shift_ev(440.0, 340.0, Hit::Selection),
            clicks: Clicks::Single,
        });
        s.apply(Command::Motion(shift_ev(470.0, 370.0, Hit::Selection)));
        assert_eq!(
            members(&s),
            [Placed::Annotation(0), Placed::Annotation(2)],
            "Shift adds while dragged"
        );
        s.apply(Command::Release(shift_ev(470.0, 370.0, Hit::Selection)));
        assert_eq!(members(&s), [Placed::Annotation(0), Placed::Annotation(2)]);
        shift_click(&mut s, 300.0, 380.0, Hit::Selection);
        assert_eq!(s.group_len(), 2, "a Shift click on nothing keeps the group");
        click(&mut s, 300.0, 380.0, Hit::Selection);
        assert_eq!(s.group_len(), 0, "a click on nothing lets go");

        key(&mut s, Action::ToggleMarkers);
        drag(&mut s, (100.0, 100.0), (500.0, 400.0), Hit::Selection);
        assert_eq!(
            members(&s),
            [Placed::Drawing(0), Placed::Drawing(1)],
            "hidden comments are not picked"
        );
    }

    #[test]
    fn dragging_a_grouped_thing_moves_the_group_as_one() {
        let mut s = placed();
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        drag(&mut s, (325.0, 165.0), (425.0, 215.0), Hit::Drawing(0));
        let where_ = |s: &Session| -> Vec<(i32, i32)> {
            let mut at = Vec::new();
            for a in s.annotations() {
                at.push(match a.target {
                    Target::Marker(p) => (p.x, p.y),
                    Target::Area(r) => (r.x, r.y),
                });
            }
            for d in s.drawings() {
                let (from, _) = anchors(&d.shape);
                at.push((from.x, from.y));
            }
            at
        };
        assert_eq!(
            where_(&s),
            [(250, 200), (300, 250), (450, 350), (400, 200), (420, 350)],
            "all moved by (100, 50) but marker 3, which is not grouped"
        );
        assert!(matches!(
            s.drawings()[0].shape,
            Shape::Arrow { to, .. } if (to.x, to.y) == (450, 230)
        ));

        // The arrow's head is 50 px from the right edge, so the group goes
        // no further, and nothing in it changes place against the rest.
        drag(&mut s, (300.0, 250.0), (800.0, 250.0), Hit::Annotation(1));
        assert_eq!(
            where_(&s),
            [(300, 200), (350, 250), (450, 350), (450, 200), (470, 350)]
        );
        assert_eq!(members(&s), ENCLOSED, "a drag keeps the group");

        click(&mut s, 300.0, 200.0, Hit::Annotation(0));
        assert_eq!(members(&s), [Placed::Annotation(0)], "a click narrows it");
        shift_click(&mut s, 460.0, 210.0, Hit::Drawing(0));
        assert_eq!(members(&s), [Placed::Annotation(0), Placed::Drawing(0)]);
        shift_click(&mut s, 300.0, 200.0, Hit::Annotation(0));
        assert_eq!(members(&s), [Placed::Drawing(0)], "Shift takes it out");
        drag(&mut s, (450.0, 350.0), (440.0, 360.0), Hit::Annotation(2));
        assert_eq!(
            members(&s),
            [Placed::Annotation(2)],
            "the press picks it alone"
        );
        assert!(matches!(s.annotations()[2].target, Target::Marker(p) if (p.x, p.y) == (440, 360)));
    }

    #[test]
    fn keys_act_on_the_group() {
        let mut s = placed();
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        key(&mut s, Action::Swatch(Swatch::Blue));
        key(&mut s, Action::SizeStep { up: true });
        for d in s.drawings() {
            assert_eq!((d.style.color, d.style.size), (Swatch::Blue, Size::Large));
        }
        assert_eq!(
            s.style().color,
            Swatch::Blue,
            "and the style for what comes next"
        );

        assert_eq!(key(&mut s, Action::Escape), Outcome::Continue);
        assert_eq!(s.group_len(), 0, "Escape lets go of the group first");
        assert_eq!(s.annotations().len(), 3);
        assert_eq!(key(&mut s, Action::Escape), Outcome::Cancel);

        let mut s = placed();
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        key(&mut s, Action::Backspace);
        assert_eq!((s.annotations().len(), s.drawings().len()), (1, 0));
        assert_eq!(s.annotations()[0].comment, "three");
        assert_eq!(s.group_len(), 0);
        click(&mut s, 450.0, 350.0, Hit::Annotation(0));
        key(&mut s, Action::Delete);
        assert!(s.annotations().is_empty(), "Delete removes the group");

        // Ctrl+Z takes the newest mark out of the group too, so Escape then
        // cancels.
        let mut s = placed();
        click(&mut s, 450.0, 350.0, Hit::Annotation(2));
        key(&mut s, Action::Undo);
        assert_eq!(s.group_len(), 0);
        assert_eq!(key(&mut s, Action::Escape), Outcome::Cancel);

        // H takes the comments out of the group, so the group never deletes
        // what is not on screen; a click on a comment H hid during it does
        // not pick it back.
        let mut s = placed();
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        key(&mut s, Action::ToggleMarkers);
        assert_eq!(members(&s), [Placed::Drawing(0), Placed::Drawing(1)]);
        key(&mut s, Action::ToggleMarkers);
        assert_eq!(members(&s), [Placed::Drawing(0), Placed::Drawing(1)]);
        press(&mut s, 450.0, 350.0, Hit::Annotation(2));
        key(&mut s, Action::ToggleMarkers);
        release(&mut s, 450.0, 350.0, Hit::Nothing);
        assert_eq!(s.group_len(), 0);
        key(&mut s, Action::Delete);
        assert_eq!(
            (s.annotations().len(), s.drawings().len()),
            (0, 0),
            "with no group, Delete clears all"
        );
    }

    #[test]
    fn the_group_belongs_to_the_select_tool() {
        let mut s = annotating();
        key(&mut s, Action::Tool(Tool::Arrow));
        drag(&mut s, (150.0, 150.0), (250.0, 200.0), Hit::Selection);
        assert_eq!(s.selected(), Some(0));
        key(&mut s, Action::Tool(Tool::Select));
        assert_eq!(s.selected(), None);
        assert_eq!(members(&s), [Placed::Drawing(0)], "the selected drawing");
        key(&mut s, Action::Tool(Tool::Line));
        assert_eq!(s.group_len(), 0, "leaving the tool lets go");

        // A double-click opens a comment or edits a text; a text finished
        // there is the group.
        let mut s = placed();
        s.apply(Command::Press {
            ev: ev(150.0, 150.0, Hit::Annotation(0)),
            clicks: Clicks::Double,
        });
        release(&mut s, 150.0, 150.0, Hit::Nothing);
        assert!(matches!(s.phase(), Phase::Popup(p) if p.index == 0));
        key(&mut s, Action::Escape);
        s.apply(Command::Press {
            ev: ev(325.0, 305.0, Hit::Drawing(1)),
            clicks: Clicks::Double,
        });
        release(&mut s, 325.0, 305.0, Hit::TextBox);
        assert!(matches!(s.phase(), Phase::Text(t) if t.index == 1));
        key(&mut s, Action::Enter);
        assert_eq!(members(&s), [Placed::Drawing(1)]);
        assert_eq!(s.selected(), None);
    }

    /// The comments in a moved group take the window under their new place,
    /// at the release or at a finish in the middle of the drag, as a single
    /// marker dragged in the Comment tool does.
    #[test]
    fn moved_comments_take_their_new_window_however_the_drag_ends() {
        let start = || {
            let mut out = output(1280, 720, 1.0);
            out.windows = vec![
                window(4, Rect::new(0, 0, 640, 720)),
                window(5, Rect::new(640, 0, 640, 720)),
            ];
            let mut s = Session::new(vec![out]);
            drag(&mut s, (100.0, 100.0), (1000.0, 500.0), Hit::Nothing);
            marker(&mut s, 500.0, 200.0, "one");
            s
        };
        fn first_app(s: &Session) -> Option<&str> {
            s.annotations().first().and_then(app_id)
        }

        let mut s = start();
        assert_eq!(first_app(&s), Some("app4"));
        key(&mut s, Action::Tool(Tool::Select));
        drag(&mut s, (500.0, 200.0), (700.0, 200.0), Hit::Annotation(0));
        assert_eq!(first_app(&s), Some("app5"), "at the release");

        let mut s = start();
        key(&mut s, Action::Tool(Tool::Select));
        press(&mut s, 500.0, 200.0, Hit::Annotation(0));
        s.apply(Command::Motion(ev(700.0, 200.0, Hit::Annotation(0))));
        assert_eq!(key(&mut s, Action::Enter), Outcome::Done(Finish::Report));
        assert_eq!(
            first_app(&s),
            Some("app5"),
            "at a finish in the group's drag"
        );

        let mut s = start();
        press(&mut s, 500.0, 200.0, Hit::Annotation(0));
        s.apply(Command::Motion(ev(700.0, 200.0, Hit::Annotation(0))));
        assert_eq!(key(&mut s, Action::Copy), Outcome::Done(Finish::Image));
        assert_eq!(
            first_app(&s),
            Some("app5"),
            "at a finish in a single marker's drag"
        );

        // A key that empties the group during its drag leaves the marker
        // where it was carried, and the release still records its window.
        for action in [
            Action::Escape,
            Action::ToggleMarkers,
            Action::Tool(Tool::Comment),
        ] {
            let mut s = start();
            key(&mut s, Action::Tool(Tool::Select));
            press(&mut s, 500.0, 200.0, Hit::Annotation(0));
            s.apply(Command::Motion(ev(700.0, 200.0, Hit::Annotation(0))));
            key(&mut s, action.clone());
            assert_eq!(s.group_len(), 0);
            release(&mut s, 700.0, 200.0, Hit::Selection);
            assert_eq!(first_app(&s), Some("app5"), "after {action:?}");
        }
    }

    /// A tool switch in the middle of a press does not leave a group
    /// outside the Select tool, nor a selected drawing inside it.
    #[test]
    fn a_tool_switch_during_a_press_keeps_the_group_to_the_select_tool() {
        let mut s = placed();
        press(&mut s, 140.0, 140.0, Hit::Selection);
        s.apply(Command::Motion(ev(380.0, 320.0, Hit::Selection)));
        key(&mut s, Action::Tool(Tool::Arrow));
        assert_eq!(members(&s), [], "the band is gone with the tool");
        assert_eq!(s.provisional(), None);
        release(&mut s, 380.0, 320.0, Hit::Selection);
        assert_eq!(s.group_len(), 0);
        key(&mut s, Action::Backspace);
        assert_eq!((s.annotations().len(), s.drawings().len()), (3, 2));

        // A stroke begun in the Arrow tool and ended in the Select tool is
        // the group, not a selected drawing.
        press(&mut s, 150.0, 350.0, Hit::Selection);
        s.apply(Command::Motion(ev(230.0, 380.0, Hit::Selection)));
        key(&mut s, Action::Tool(Tool::Select));
        release(&mut s, 230.0, 380.0, Hit::Selection);
        assert_eq!(s.selected(), None);
        assert_eq!(members(&s), [Placed::Drawing(2)]);

        // A text moved by its body in the Text tool, with the tool switched
        // before it moves, is the group too.
        key(&mut s, Action::Tool(Tool::Text));
        press(&mut s, 325.0, 305.0, Hit::Drawing(1));
        key(&mut s, Action::Tool(Tool::Select));
        s.apply(Command::Motion(ev(345.0, 325.0, Hit::Drawing(1))));
        release(&mut s, 345.0, 325.0, Hit::Drawing(1));
        assert_eq!(s.selected(), None);
        assert_eq!(members(&s), [Placed::Drawing(1)]);
        key(&mut s, Action::Swatch(Swatch::Blue));
        assert_eq!(
            s.drawings()[0].style.color,
            Swatch::Red,
            "the arrow is untouched"
        );
    }

    #[test]
    fn the_eye_button_takes_comments_out_of_the_group_as_h_does() {
        let mut s = placed();
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Eye));
        assert!(s.markers_hidden());
        assert_eq!(members(&s), [Placed::Drawing(0), Placed::Drawing(1)]);
    }

    /// The outline key leaves a group of mixed drawings alike: outlined
    /// unless all already are. The style for what comes next follows.
    #[test]
    fn the_outline_key_makes_a_group_alike() {
        let mut s = placed();
        let outlines =
            |s: &Session| -> Vec<bool> { s.drawings().iter().map(|d| d.style.outline).collect() };
        assert_eq!(outlines(&s), [true, true]);
        click(&mut s, 325.0, 165.0, Hit::Drawing(0));
        key(&mut s, Action::ToggleOutline);
        assert_eq!(outlines(&s), [false, true]);
        drag(&mut s, (140.0, 140.0), (380.0, 320.0), Hit::Selection);
        key(&mut s, Action::ToggleOutline);
        assert_eq!(outlines(&s), [true, true]);
        assert!(s.style().outline);
        click(&mut s, 0.0, 0.0, Hit::Toolbar(Button::Outline));
        assert_eq!(outlines(&s), [false, false]);
        assert!(!s.style().outline);
    }
}
