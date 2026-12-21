//! Probe lines: machine-readable state on stdout when BNKSCREENSHOT_PROBE=1,
//! one per committed frame and one per milestone of the Done path. The UI
//! tests wait on them. Frame and done lines are held until the requests they
//! report (a commit, the clipboard selection) have been written to the
//! compositor's socket, so a test that acts on a line acts on state the
//! compositor already has. Positions in keys, toolbar, popover,
//! popup_buttons and delete are centers in output-local logical pixels, which
//! is what a pointer client aims at; the selection is in device pixels.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use crate::layout::Layout;
use crate::platform::geom::Rect;
use crate::session::{Finish, Hit, Phase, PopupMode, Session, Target};

pub struct Probe {
    enabled: bool,
    frames: u64,
    held: Vec<String>,
}

impl Probe {
    pub fn from_env() -> Self {
        Self {
            enabled: std::env::var_os("BNKSCREENSHOT_PROBE").is_some_and(|v| v == "1"),
            frames: 0,
            held: Vec::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn frame(
        &mut self,
        output_name: &str,
        session: &Session,
        layout: &Layout,
        buffer: (u32, u32),
    ) {
        self.frames += 1;
        if self.enabled {
            self.held.push(frame_line(
                self.frames,
                output_name,
                session,
                layout,
                buffer,
            ));
        }
    }

    /// Print the held lines. Called once nothing is left queued for the
    /// compositor.
    pub fn sent(&mut self) {
        for line in self.held.drain(..) {
            emit(&line);
        }
    }

    pub fn done(&mut self, finish: Finish, path: Option<&Path>, width: u32, height: u32) {
        if self.enabled {
            let path = path.map_or_else(|| "-".to_string(), |p| p.display().to_string());
            self.held.push(format!(
                "probe done finish={} path={path} width={width} height={height}",
                finish.name()
            ));
        }
    }
}

/// The line a serving thread prints once its write completed.
pub fn served(enabled: bool, mime: &str, bytes: usize) {
    if enabled {
        emit(&format!("probe served mime={mime} bytes={bytes}"));
    }
}

/// Print one line and flush, so a reader sees it at once through a pipe.
fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn frame_line(
    n: u64,
    output_name: &str,
    session: &Session,
    layout: &Layout,
    (w, h): (u32, u32),
) -> String {
    let mut s = String::with_capacity(256);
    let i = layout.output;
    let _ = write!(
        s,
        "probe frame={n} output={output_name} phase={} buffer={w}x{h}",
        session.phase().name()
    );
    match session.selection().filter(|sel| sel.output == i) {
        Some(sel) => {
            let r = sel.rect;
            let _ = write!(s, " selection={},{},{},{}", r.x, r.y, r.w, r.h);
        }
        None => s.push_str(" selection=-"),
    }
    s.push_str(" hover=");
    hover(&mut s, session, i);
    let _ = write!(s, " annotations={}", session.annotations().len());
    match session.phase() {
        Phase::Popup(p) => {
            let mode = match p.mode {
                PopupMode::New => "new",
                PopupMode::Edit => "edit",
            };
            let _ = write!(s, " popup={mode}:{}", p.index + 1);
        }
        _ => s.push_str(" popup=-"),
    }
    let chars = session.field().map_or(0, |f| f.char_count());
    let _ = write!(
        s,
        " field={chars} markers={}",
        if session.markers_hidden() {
            "hidden"
        } else {
            "shown"
        }
    );
    s.push_str(" keys=");
    points(
        &mut s,
        layout.s,
        layout.key_bar.iter().flat_map(|b| {
            b.keys
                .iter()
                .flatten()
                .map(|&(cap, name, _)| (name.text, cap))
        }),
    );
    s.push_str(" toolbar=");
    let toolbar = layout.toolbar.as_ref();
    points(
        &mut s,
        layout.s,
        toolbar
            .into_iter()
            .flat_map(|t| t.buttons.iter().map(|&(b, r)| (b.name(), r))),
    );
    s.push_str(" popup_buttons=");
    points(
        &mut s,
        layout.s,
        layout.popup.iter().flat_map(|p| {
            p.buttons
                .iter()
                .flatten()
                .map(|b| (b.button.name(), b.rect))
        }),
    );
    let style = session.style();
    let _ = write!(
        s,
        " tool={} color={} size={} outline={} drawings={}",
        session.tool().name(),
        style.color.name(),
        style.size.name(),
        if style.outline { "on" } else { "off" },
        session.drawings().len()
    );
    match session.selected() {
        Some(d) => {
            let _ = write!(s, " selected={}", d + 1);
        }
        None => s.push_str(" selected=-"),
    }
    let _ = write!(s, " group={}", session.group_len());
    s.push_str(" popover=");
    points(
        &mut s,
        layout.s,
        layout
            .popover
            .iter()
            .flat_map(|p| p.slots().iter().map(|&(c, r)| (c.name(), r))),
    );
    s.push_str(" delete=");
    let mut number = String::new();
    if let Some((d, _)) = layout.delete_text {
        let _ = write!(number, "{}", d + 1);
    }
    points(
        &mut s,
        layout.s,
        layout
            .delete_text
            .iter()
            .map(|&(_, r)| (number.as_str(), r)),
    );
    s
}

/// What the pointer is over on output i.
fn hover(s: &mut String, session: &Session, i: usize) {
    if session.pointer().is_none_or(|p| p.output != i) {
        s.push('-');
        return;
    }
    let _ = match session.hover() {
        Hit::Toolbar(b) => write!(s, "button:{}", b.name()),
        Hit::PopupButton(b) => write!(s, "button:{}", b.name()),
        Hit::Choice(c) => write!(s, "choice:{}", c.name()),
        Hit::Annotation(i) => match session.annotations().get(i).map(|a| a.target) {
            Some(Target::Area(_)) => write!(s, "area:{}", i + 1),
            _ => write!(s, "marker:{}", i + 1),
        },
        Hit::Drawing(d) => write!(s, "drawing:{}", d + 1),
        Hit::TextEdge(d) => write!(s, "text-edge:{}", d + 1),
        Hit::Handle(d, _) => write!(s, "handle:{}", d + 1),
        Hit::Grip(g) => write!(s, "grip:{}", g.name()),
        Hit::PopupField => write!(s, "field"),
        Hit::TextBox => write!(s, "text"),
        Hit::DeleteText(d) => write!(s, "delete:{}", d + 1),
        Hit::Selection | Hit::Nothing => write!(s, "-"),
    };
}

/// name@x,y;name@x,y with each rect's center in logical pixels, or - when
/// there are none.
fn points<'a>(s: &mut String, scale: f64, items: impl Iterator<Item = (&'a str, Rect)>) {
    let start = s.len();
    for (name, r) in items {
        if s.len() > start {
            s.push(';');
        }
        let x = (f64::from(r.x) + f64::from(r.w) / 2.0) / scale;
        let y = (f64::from(r.y) + f64::from(r.h) / 2.0) / scale;
        let _ = write!(s, "{name}@{},{}", coord(x), coord(y));
    }
    if s.len() == start {
        s.push('-');
    }
}

/// A logical coordinate with one decimal, or none when it is whole.
fn coord(v: f64) -> String {
    let tenths = (v * 10.0).round() / 10.0;
    if tenths.fract() == 0.0 {
        format!("{tenths:.0}")
    } else {
        format!("{tenths:.1}")
    }
}

#[cfg(test)]
mod tests {
    use crate::app::probe::*;
    use crate::render::text::tests::fixture_text;
    use crate::session::{Clicks, Command, Output};

    fn session() -> Session {
        Session::new(vec![Output {
            logical: Rect::new(0, 0, 1280, 720),
            width: 1280,
            height: 720,
            s: 1.0,
            windows: Vec::new(),
        }])
    }

    /// Drag from one device point to another, as the pointer would.
    fn drag(session: &mut Session, layout: &mut Layout, from: (f64, f64), to: (f64, f64)) {
        let text = fixture_text(&layout.faces.all());
        for (i, &(x, y)) in [from, to].iter().enumerate() {
            layout.update(session, &text);
            let ev = layout.pointer_event(session, &text, x, y, false);
            session.apply(Command::Motion(ev));
            session.apply(if i == 0 {
                Command::Press {
                    ev,
                    clicks: Clicks::Single,
                }
            } else {
                Command::Release(ev)
            });
        }
        layout.update(session, &text);
    }

    /// The fields and their order are what the UI tests parse.
    #[test]
    fn a_selecting_frame_lists_every_field_in_order() {
        let session = session();
        let layout = Layout::new(0, 1.0, 1280, 720, false);
        let line = frame_line(1, "HEADLESS-1", &session, &layout, (1280, 720));
        assert_eq!(
            line,
            "probe frame=1 output=HEADLESS-1 phase=selecting buffer=1280x720 selection=- \
             hover=- annotations=0 popup=- field=0 markers=shown keys=- toolbar=- \
             popup_buttons=- tool=comment color=red size=medium outline=on drawings=0 \
             selected=- group=0 popover=- delete=-"
        );
    }

    /// Once a region is selected the line carries it in device pixels and
    /// the toolbar's button centers in logical pixels.
    #[test]
    fn an_annotating_frame_carries_the_selection_and_the_toolbar() {
        let mut session = session();
        let mut layout = Layout::new(0, 2.0, 1280, 720, false);
        drag(&mut session, &mut layout, (200.0, 200.0), (1000.0, 600.0));
        let line = frame_line(7, "out", &session, &layout, (1280, 720));
        assert!(line.contains(" phase=annotating "), "{line}");
        assert!(line.contains(" selection=200,200,800,400 "), "{line}");
        let toolbar = layout.toolbar.as_ref().expect("toolbar");
        let copy = toolbar.button(crate::session::Button::Copy).expect("copy");
        let x = (f64::from(copy.x) + f64::from(copy.w) / 2.0) / 2.0;
        let y = (f64::from(copy.y) + f64::from(copy.h) / 2.0) / 2.0;
        let expected = format!("copy@{},{}", coord(x), coord(y));
        assert!(line.contains(&expected), "{line} lacks {expected}");
        assert!(line.contains(" toolbar=select@"), "{line}");
    }

    #[test]
    fn coordinates_print_whole_or_with_one_decimal() {
        assert_eq!(coord(640.0), "640");
        assert_eq!(coord(426.666), "426.7");
        assert_eq!(coord(12.04), "12");
    }
}
