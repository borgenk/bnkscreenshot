//! The text report that goes to the clipboard beside the PNG: where the image
//! is, what it shows, and every comment and drawing with its position in the
//! image.
//!
//! ```text
//! Screenshot: /home/user/Pictures/bnkscreenshot/2026-12-06_03-12-04.png
//! Size: 1600x900 pixels, from 120,340 on output-1
//! Window: editor "Example"
//!
//! 1. Fix the spacing here
//!    Marker at 412,233
//!    Window: editor "Example"
//! 2. (no comment)
//!    Area at 80,120, 300x140
//!
//! Drawn on the image:
//! - Arrow from 40,60 to 200,150
//! - Text "Too big" at 300,20
//! ```
//!
//! Coordinates in the header are the output's device pixels; every other
//! coordinate is relative to the image.

use std::fmt::Write;
use std::path::Path;

use crate::platform::geom::Point;
use crate::session::{Annotation, Drawing, Selection, Shape, Target, WindowRef};

const TITLE_MAX: usize = 80;
const APP_ID_MAX: usize = 40;

/// Where the PNG went.
pub enum Saved<'a> {
    Path(&'a Path),
    Failed(&'a str),
}

pub fn report(
    saved: &Saved,
    selection: &Selection,
    output_name: &str,
    annotations: &[Annotation],
    drawings: &[Drawing],
) -> String {
    let mut out = String::new();
    match saved {
        Saved::Path(p) => {
            let _ = writeln!(out, "Screenshot: {}", p.display());
        }
        Saved::Failed(e) => {
            let _ = writeln!(out, "Screenshot: not saved ({})", sanitize(e));
        }
    }
    let r = selection.rect;
    let _ = writeln!(
        out,
        "Size: {}x{} pixels, from {},{} on {}",
        r.w,
        r.h,
        r.x,
        r.y,
        sanitize(output_name)
    );
    if let Some(w) = &selection.window {
        let _ = writeln!(out, "Window: {}", window(w));
    }
    let origin = Point::new(r.x, r.y);
    let image = |p: Point| (p.x - origin.x, p.y - origin.y);

    if !annotations.is_empty() {
        out.push('\n');
    }
    for (i, a) in annotations.iter().enumerate() {
        let comment = sanitize(&a.comment);
        let comment = if comment.is_empty() {
            "(no comment)".to_owned()
        } else {
            comment
        };
        let _ = writeln!(out, "{}. {comment}", i + 1);
        match a.target {
            Target::Marker(p) => {
                let (x, y) = image(p);
                let _ = writeln!(out, "   Marker at {x},{y}");
            }
            Target::Area(rect) => {
                let (x, y) = image(Point::new(rect.x, rect.y));
                let _ = writeln!(out, "   Area at {x},{y}, {}x{}", rect.w, rect.h);
            }
        }
        if let Some(w) = &a.window {
            let _ = writeln!(out, "   Window: {}", window(w));
        }
    }

    if !drawings.is_empty() {
        out.push_str("\nDrawn on the image:\n");
    }
    for d in drawings {
        match &d.shape {
            Shape::Arrow { from, to } | Shape::Line { from, to } => {
                let kind = if matches!(d.shape, Shape::Arrow { .. }) {
                    "Arrow"
                } else {
                    "Line"
                };
                let (fx, fy) = image(*from);
                let (tx, ty) = image(*to);
                let _ = writeln!(out, "- {kind} from {fx},{fy} to {tx},{ty}");
            }
            Shape::Text { at, text } => {
                let (x, y) = image(*at);
                let _ = writeln!(out, "- Text \"{}\" at {x},{y}", quote(&sanitize(text)));
            }
        }
    }
    out
}

/// `app_id "title"`, or just the app_id when there is no title.
fn window(w: &WindowRef) -> String {
    let app_id = truncate(&sanitize(&w.app_id), APP_ID_MAX);
    let app_id = if app_id.is_empty() {
        "unknown".to_owned()
    } else {
        app_id
    };
    match w.title.as_deref().map(sanitize) {
        Some(title) if !title.is_empty() => {
            format!("{app_id} \"{}\"", quote(&truncate(&title, TITLE_MAX)))
        }
        _ => app_id,
    }
}

/// One line of plain text: whitespace runs become one space, other control
/// characters (C0 and C1) are removed, and the ends are trimmed.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if c.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    out
}

/// s cut to max chars with "..." after the cut.
fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}...", s.get(..at).unwrap_or(s).trim_end()),
        None => s.to_owned(),
    }
}

/// s for use inside double quotes: backslashes and quotes escaped.
fn quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::field::MAX_FIELD_CHARS;
    use crate::platform::geom::{Point, Rect};
    use crate::report::*;
    use crate::session::{Annotation, Drawing, Selection, Shape, Target, WindowRef};
    use crate::style::Style;

    fn editor() -> WindowRef {
        WindowRef {
            app_id: "editor".into(),
            title: Some("Example".into()),
        }
    }

    fn annotation(target: Target, comment: &str, window: Option<WindowRef>) -> Annotation {
        Annotation::for_test(target, comment, window)
    }

    #[test]
    fn the_full_report_reads_exactly() {
        let selection = Selection {
            output: 0,
            rect: Rect::new(120, 340, 1600, 900),
            window: Some(editor()),
        };
        let annotations = [
            annotation(
                Target::Marker(Point::new(532, 573)),
                "Fix the spacing here",
                Some(editor()),
            ),
            annotation(
                Target::Area(Rect::new(200, 460, 300, 140)),
                "This card is misaligned",
                None,
            ),
            annotation(Target::Marker(Point::new(130, 355)), "  ", None),
        ];
        let drawings = [
            Drawing::for_test(
                Shape::Arrow {
                    from: Point::new(160, 400),
                    to: Point::new(320, 490),
                },
                Style::default(),
            ),
            Drawing::for_test(
                Shape::Line {
                    from: Point::new(130, 350),
                    to: Point::new(210, 350),
                },
                Style::default(),
            ),
            Drawing::for_test(
                Shape::Text {
                    at: Point::new(420, 360),
                    text: "Too \"big\"".into(),
                },
                Style::default(),
            ),
        ];
        let path = Path::new("/home/user/Pictures/bnkscreenshot/2026-12-06_03-12-04.png");
        let text = report(
            &Saved::Path(path),
            &selection,
            "output-1",
            &annotations,
            &drawings,
        );
        assert_eq!(
            text,
            "Screenshot: /home/user/Pictures/bnkscreenshot/2026-12-06_03-12-04.png\n\
             Size: 1600x900 pixels, from 120,340 on output-1\n\
             Window: editor \"Example\"\n\
             \n\
             1. Fix the spacing here\n   \
             Marker at 412,233\n   \
             Window: editor \"Example\"\n\
             2. This card is misaligned\n   \
             Area at 80,120, 300x140\n\
             3. (no comment)\n   \
             Marker at 10,15\n\
             \n\
             Drawn on the image:\n\
             - Arrow from 40,60 to 200,150\n\
             - Line from 10,10 to 90,10\n\
             - Text \"Too \\\"big\\\"\" at 300,20\n"
        );
    }

    /// Titles and app ids are cut short; a comment, which the field caps,
    /// never is.
    #[test]
    fn a_full_length_comment_is_reported_whole() {
        let selection = Selection {
            output: 0,
            rect: Rect::new(100, 100, 400, 300),
            window: None,
        };
        let comment = "abcdefghij".repeat(MAX_FIELD_CHARS / 10);
        let text = report(
            &Saved::Failed("permission denied"),
            &selection,
            "HDMI-A-1",
            &[annotation(
                Target::Marker(Point::new(200, 150)),
                &comment,
                None,
            )],
            &[],
        );
        assert!(text.contains(&format!("\n1. {comment}\n")), "{text}");
    }

    #[test]
    fn a_bare_selection_is_just_the_header() {
        let selection = Selection {
            output: 0,
            rect: Rect::new(100, 100, 400, 300),
            window: None,
        };
        let text = report(
            &Saved::Failed("permission denied"),
            &selection,
            "HDMI-A-1",
            &[],
            &[],
        );
        assert_eq!(
            text,
            "Screenshot: not saved (permission denied)\n\
             Size: 400x300 pixels, from 100,100 on HDMI-A-1\n"
        );
    }

    #[test]
    fn drawings_alone_follow_the_header_after_a_blank_line() {
        let selection = Selection {
            output: 0,
            rect: Rect::new(0, 0, 50, 50),
            window: None,
        };
        let drawings = [Drawing::for_test(
            Shape::Line {
                from: Point::new(1, 2),
                to: Point::new(3, 4),
            },
            Style::default(),
        )];
        let text = report(&Saved::Failed("x"), &selection, "o", &[], &drawings);
        assert!(
            text.ends_with("on o\n\nDrawn on the image:\n- Line from 1,2 to 3,4\n"),
            "{text}"
        );
    }

    #[test]
    fn sanitize_strips_controls_and_collapses_whitespace() {
        assert_eq!(sanitize("  a\tb\n\nc  "), "a b c");
        assert_eq!(sanitize("bell\u{7}here\u{85}x\u{9b}y"), "bellhere xy");
        assert_eq!(sanitize("\u{1b}[31mred"), "[31mred");
        assert_eq!(sanitize(""), "");
    }

    #[test]
    fn titles_and_app_ids_are_truncated_and_quotes_escaped() {
        let w = WindowRef {
            app_id: "a".repeat(50),
            title: Some(format!("say \"hi\" {}", "x".repeat(100))),
        };
        let line = window(&w);
        let (app_id, title) = line.split_once(' ').expect("two parts");
        assert_eq!(app_id, format!("{}...", "a".repeat(40)));
        assert!(title.starts_with("\"say \\\"hi\\\" xxx"), "{title}");
        assert!(title.ends_with("...\""), "{title}");
        let w = WindowRef {
            app_id: String::new(),
            title: None,
        };
        assert_eq!(window(&w), "unknown");
    }
}
